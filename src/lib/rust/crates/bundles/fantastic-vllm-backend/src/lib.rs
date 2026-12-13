//! vLLM LLM bundle — talks to a vLLM server DIRECTLY.
//!
//! It speaks vLLM's own OpenAI-compatible surface —
//! `POST {endpoint}/chat/completions` — with no proxy and no protocol
//! translation in between. NO native tool-calling: the provider streams raw
//! text and ai-core reads its calls out of the finished answer through the dialect layer.
//!
//! What is vLLM-specific, and why each piece exists (as measured on a production
//! deployment of Qwen3.8-27B-FP8 on vLLM 0.27.1):
//!
//! - THE THOUGHT CHANNEL. With `--reasoning-parser qwen3` the thought streams
//!   as `delta.reasoning_content` (some versions: `delta.reasoning`) and only
//!   the answer as `delta.content`. Reading `content` alone drops whole passes.
//! - A DEAD PASS — all thinking, no answer — is the worst outcome in an agent
//!   loop. `thinking_token_budget` is vLLM's hard stop for it: once spent, vLLM
//!   injects the end-of-reasoning token and the model continues into the
//!   answer. It must be BELOW `max_tokens` or it never fires. The pass's cap
//!   ([`fantastic_ai::record::thinking_cap`], #782: half the chat's `max_tokens`, none
//!   when it names none) is sent as it.
//! - THE EFFORT (#965): the pass's effort is sent as vLLM's `reasoning_effort`, the
//!   chat-template input a reasoning model's template reads (`low|medium|high`; our
//!   `max` is its `high`); no effort, none is sent.
//! - ONE system message, at index 0 — Qwen's chat template raises "System
//!   message must be at the beginning" otherwise.
//! - IMAGES (#622): a request's image bytes come on the binary path
//!   ([`fantastic_ai::image_bytes`]); a message with images is sent with `content` as
//!   parts, each image an `image_url` with a `data:` URL before the text.
//! - A stream that ends with NO `finish_reason` means vLLM died mid-answer;
//!   that is an error, never a completion.
//! - The KV-cache SESSION TABLE ([`SessionTable`]): vLLM's prefix cache makes a
//!   warm conversation answer ~6.5× faster; past the server's KV capacity it
//!   preempts and a preempted conversation re-prefills from scratch. The table
//!   keeps the number of LIVE conversations under that ceiling and rotates the
//!   least-recently-used one out.
//! - THE KEY, when the door needs one (an HTTPS door in front of a GPU server
//!   takes `Authorization: Bearer <key>`). Read before EACH
//!   request from the record's `credentials` ref in a credential store
//!   (`fantastic_ai::credentials`), never the environment or the record; a
//!   record with no `credentials` sends no header at all, so a local vLLM
//!   started without `--api-key` keeps working. A 401 or 403 says to name
//!   `credentials`.

#![recursion_limit = "256"]

use async_trait::async_trait;
use fantastic_ai::credentials::KeySource;
use fantastic_ai::provider::{
    Provider, ProviderError, ProviderEvent, ProviderReport, ProviderStream, ReportCell, Stalled,
    Unconfigured,
};
use fantastic_ai::constants::default_max_tokens;
use fantastic_ai::record::{effort_of, thinking_cap, Credentials, Effort};
use fantastic_ai::think::{decode_openai_delta, ThinkWrap};
use fantastic_ai::{agent_loop::BackendConfig, helpers, verbs};
use fantastic_kernel::bundle::{BundleError, Handler, Reply};
use schemars::JsonSchema;
use serde::Deserialize;
use fantastic_kernel::{AgentId, Kernel, TaskId};
use futures_util::StreamExt;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// The handler module id a record names to select this bundle.
pub const HANDLER_MODULE: &str = "vllm_backend.tools";

/// The name every refusal carries.
const NAME: &str = "vllm_backend";

pub mod server;

const CFG: BackendConfig = BackendConfig {
    name: NAME,
    // A server's window is the record's to name (`context_window`); the kernel
    // cannot read it.
    model_window: fantastic_ai::constants::DEFAULT_CONTEXT_WINDOW,
};

// ─── sampling ───────────────────────────────────────────────────────────────

/// THE SAMPLING KNOBS A REQUEST MAY CARRY: the calling chat's (#632: the request knobs are
/// the chat's, sent with each `complete`), in a fixed key order. A knob the chat leaves out
/// is NOT sent: the server's own defaults (the model card) apply. How much the model
/// thinks is the pass's effort (#965), mapped in [`VllmProvider::body`].
const SAMPLING_KEYS: [&str; 3] = ["temperature", "top_p", "top_k"];

/// Below this, NO thinking budget is sent: a handful of tokens of thinking is
/// no thinking, and a model starved of it stops with an empty answer.
pub const BUDGET_FLOOR: i64 = 256;

/// Sent only when the chat sets them — never defaulted. Penalties especially:
/// `presence_penalty` 0.7 caused looping and `frequency_penalty` collapsed the
/// output into sub-word garbage at ~31k chars; both 0 stayed clean to ~87k.
pub const PASSTHROUGH: [&str; 7] = [
    "min_p",
    "presence_penalty",
    "frequency_penalty",
    "repetition_penalty",
    "no_repeat_ngram_size",
    "seed",
    "stop",
];

// ─── connection ─────────────────────────────────────────────────────────────

/// TWO timeouts on purpose. A stopped instance drops SYNs silently, so one long
/// timeout would hang a caller for the whole read deadline; connect fails fast.
/// Read is long because a max-length generation decodes for many minutes.
/// Both are that deployment's values; each is a record field.
pub const CONNECT_TIMEOUT: f64 = 5.0;
pub const READ_TIMEOUT: f64 = 900.0;

// ─── the KV-cache session table ─────────────────────────────────────────────

/// Seconds a conversation may sit idle before its slot frees itself.
pub const KV_TTL: f64 = 1800.0;

/// The LIVE conversations on ONE vLLM endpoint, least-recently used first.
///
/// Shared by every vllm_backend agent in this kernel that names the same
/// endpoint (one table per endpoint, the closest a kernel
/// gets to "one count per GPU"). It is BOOKKEEPING, not memory management:
/// vLLM owns its prefix cache and the table frees no GPU memory — a
/// conversation rotated out here that comes back still hits whatever blocks
/// vLLM kept. What the table does is keep the conversations this kernel drives
/// at once under the server's KV ceiling, so vLLM never has to preempt one of
/// ours. It sees only THIS kernel's traffic, so it is a local policy under the
/// real ceiling.
///
/// Each admission uses the ADMITTING agent's own `kv_slots`/`kv_overflow`/
/// `kv_ttl` against the shared live set.
#[derive(Debug, Default)]
pub struct SessionTable {
    /// `(conversation key, last use)`, least-recently used FIRST — a Vec
    /// because the live set is a handful of entries and order is the point.
    live: Vec<(String, f64)>,
    evicted: u64,
    rejected: u64,
}

impl SessionTable {
    /// Mark `key` live and most-recently used. `Ok(Some(key))` names the
    /// conversation ROTATED OUT to make room (`evict`); `Err` is the
    /// `KvSlotsFull` (`reject`).
    ///
    /// # Errors
    /// `reject` and every slot is live.
    pub fn admit(
        &mut self,
        key: &str,
        slots: i64,
        overflow: &str,
        ttl: f64,
        now: f64,
    ) -> Result<Option<String>, ProviderError> {
        // idle past its TTL: the slot frees itself
        self.live.retain(|(_, last)| now - last <= ttl);
        if let Some(pos) = self.live.iter().position(|(k, _)| k == key) {
            self.live.remove(pos);
            self.live.push((key.to_string(), now));
            return Ok(None);
        }
        let mut rotated = None;
        if i64::try_from(self.live.len()).unwrap_or(i64::MAX) >= slots {
            if overflow == "reject" {
                self.rejected += 1;
                // the soonest a slot frees on its own: the idlest one's TTL
                let idlest = self.live.first().map_or(now, |(_, last)| *last);
                let retry_after = (ttl - (now - idlest)).max(0.0);
                return Err(ProviderError {
                    message: format!(
                        "{NAME}: all {slots} KV slots on this endpoint are live \
                         (kv_overflow=reject) — retry in ~{retry_after:.0}s, or set \
                         kv_overflow=evict to rotate the least-recently-used out"
                    ),
                    // the full table raises its own `KvSlotsFull(RuntimeError)`, and a
                    // raise renders as `<class name>: <message>`.
                    kind: "KvSlotsFull",
                    class: fantastic_ai::provider::ErrorClass::Pass,
                });
            }
            if !self.live.is_empty() {
                rotated = Some(self.live.remove(0).0);
                self.evicted += 1;
            }
        }
        self.live.push((key.to_string(), now));
        Ok(rotated)
    }

    /// `{live, conversations (least-recently used first), evicted, rejected}`.
    #[must_use]
    pub fn view(&self) -> Map<String, Value> {
        let mut out = Map::new();
        out.insert("live".into(), json!(self.live.len()));
        out.insert(
            "conversations".into(),
            json!(self.live.iter().map(|(k, _)| k.clone()).collect::<Vec<_>>()),
        );
        out.insert("evicted".into(), json!(self.evicted));
        out.insert("rejected".into(), json!(self.rejected));
        out
    }
}

/// What this backend keeps for the agents of ONE kernel ([`Kernel::extension`]): two
/// kernels in one process never see each other's tables, budgets or counts.
#[derive(Default)]
struct Shared {
    /// endpoint (normalised) → its session table.
    tables: Mutex<HashMap<String, SessionTable>>,
    /// What the last pass of each agent actually sent as `thinking_token_budget`. The
    /// provider is rebuilt per call, so it lives here, keyed by agent id, and reflect
    /// reads it back.
    last: Mutex<HashMap<String, Option<i64>>>,
    /// Each agent's counts, keyed by id: the stream adds to it, `usage` and `reflect`
    /// read it.
    usage: Mutex<HashMap<String, Arc<Mutex<Usage>>>>,
}

/// This backend's state on `kernel`.
fn shared(kernel: &Kernel) -> Arc<Shared> {
    kernel.extension::<Shared>("vllm.state")
}

/// Run `f` on `endpoint`'s table of this kernel, creating it on first use.
fn with_table<T>(kernel: &Kernel, endpoint: &str, f: impl FnOnce(&mut SessionTable) -> T) -> T {
    let shared = shared(kernel);
    let mut all = shared.tables.lock().expect("vllm tables poisoned");
    f(all
        .entry(endpoint.trim_end_matches('/').to_string())
        .or_default())
}

/// Seconds on a monotonic clock — only differences
/// are ever used, so the origin is arbitrary.
fn monotonic() -> f64 {
    static ORIGIN: OnceLock<Instant> = OnceLock::new();
    ORIGIN.get_or_init(Instant::now).elapsed().as_secs_f64()
}

/// The message's `content` as text (empty when absent).
fn content_text(m: &Value) -> String {
    m.get("content").map(fantastic_ai::helpers::shown).unwrap_or_default()
}

fn role(m: &Value) -> Option<&str> {
    m.get("role").and_then(Value::as_str)
}

/// A conversation's identity: its system text + first user message.
///
/// That is the PREFIX vLLM caches, and it is stable across passes because the
/// history is append-only. When compaction rewrites it, the key changes — and
/// so has the prefix, so the old cache no longer applies: counting it as a new
/// conversation is the truth, and the stale one ages out of the table.
#[must_use]
pub fn conversation_key(messages: &[Value]) -> String {
    let system = messages
        .iter()
        .filter(|m| role(m) == Some("system"))
        .map(content_text)
        .collect::<Vec<_>>()
        .join("\n\n");
    let first_user = messages
        .iter()
        .find(|m| role(m) == Some("user"))
        .map(content_text)
        .unwrap_or_default();
    let digest = Sha256::digest(format!("{system}\u{0}{first_user}").as_bytes());
    digest
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>()[..16]
        .to_string()
}

/// Tokens a chat template adds around one message (role markers, separators) — a
/// generous bound (Qwen's ChatML adds ~5).
pub const MESSAGE_OVERHEAD: i64 = 16;

/// An UPPER bound on the prompt's tokens: every byte of each message's role and
/// content (a byte-level BPE token is at least one byte) plus
/// [`MESSAGE_OVERHEAD`] per message. Never below the server's count, so a pass it
/// lets keep its `max_tokens` fits the window.
#[must_use]
pub fn prompt_bound(messages: &[Value]) -> i64 {
    messages
        .iter()
        .map(|m| {
            let role = m
                .get("role")
                .map(fantastic_ai::helpers::shown)
                .unwrap_or_default();
            let content = match m.get("content") {
                Some(Value::String(s)) => s.len(),
                Some(v) => serde_json::to_string(v).map_or(0, |s| s.len()),
                None => "null".len(),
            };
            i64::try_from(role.len() + content).unwrap_or(i64::MAX) + MESSAGE_OVERHEAD
        })
        .sum()
}

/// Every system message merged into ONE at index 0 (Qwen's template refuses a
/// system message anywhere else); the other messages keep their order, a message's
/// images as `image_url` parts of its content (#622,
/// [`fantastic_ai::image_bytes::to_openai_content`]).
#[must_use]
pub fn one_system_message(messages: &[Value]) -> Vec<Value> {
    let systems: Vec<String> = messages
        .iter()
        .filter(|m| role(m) == Some("system"))
        .map(content_text)
        .collect();
    // the agent's cache marks are anthropic's; the OpenAI wire takes none
    let rest = messages
        .iter()
        .filter(|m| role(m) != Some("system"))
        .map(|m| {
            let mut m = m.clone();
            if let Some(o) = m.as_object_mut() {
                o.remove(fantastic_ai::caching::CACHE_MARK);
            }
            fantastic_ai::image_bytes::to_openai_content(&mut m);
            m
        });
    if systems.is_empty() {
        return rest.collect();
    }
    std::iter::once(json!({"role": "system", "content": systems.join("\n\n")}))
        .chain(rest)
        .collect()
}

/// A number in its shortest form, for the timeouts a refusal names (`5`, `900`, `2.5`).
fn py_g(x: f64) -> String {
    if x == 0.0 {
        return "0".to_string();
    }
    #[allow(clippy::cast_possible_truncation)]
    let exp = x.abs().log10().floor() as i32;
    if !(-4..6).contains(&exp) {
        let s = format!("{x:.5e}");
        let (m, e) = s.split_once('e').unwrap_or((&s, "0"));
        let m = m.trim_end_matches('0').trim_end_matches('.');
        let e: i32 = e.parse().unwrap_or(0);
        return format!("{m}e{}{:02}", if e < 0 { '-' } else { '+' }, e.abs());
    }
    let decimals = usize::try_from(5 - exp).unwrap_or(0);
    let s = format!("{x:.decimals$}");
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        s
    }
}

// ─── the thinking budget a pass SENT, per agent ─────────────────────────────

// What the last pass of each agent actually sent as `thinking_token_budget` is kept
// in `Shared`, keyed by agent id.

/// One agent's token counts since its kernel started (RAM — a restart zeroes them),
/// from the `usage` of each streamed reply, side calls included (#192).
#[derive(Default)]
struct Usage {
    requests: i64,
    prompt: i64,
    output: i64,
}

/// The agent's running counts — created on first use.
fn usage_of(kernel: &Kernel, agent_id: &str) -> Arc<Mutex<Usage>> {
    let shared = shared(kernel);
    let mut table = shared.usage.lock().expect("usage table poisoned");
    Arc::clone(table.entry(agent_id.to_string()).or_default())
}

/// The agent's counts as the `usage` verb and `reflect` show them, priced (#970) at the
/// record's `prices` for its `model` ([`fantastic_ai::prices`]): `cost_usd` and its
/// breakdown, every prompt token at the input price (the counts hold no cache split).
/// A record that prices no model reports no cost; one that prices others names this
/// model in `unpriced_models`. Never $0 for an unpriced model.
fn usage_now(kernel: &Kernel, agent_id: &str) -> Value {
    let counts = usage_of(kernel, agent_id);
    let u = counts.lock().expect("usage poisoned");
    let mut out = json!({"requests": u.requests, "prompt_tokens": u.prompt, "output_tokens": u.output});
    let meta = fantastic_ai::helpers::agent_meta(&AgentId::from(agent_id), kernel);
    let book = fantastic_ai::prices::PriceBook::of(&meta);
    if book.is_empty() {
        return out;
    }
    let model = meta.get("model").and_then(Value::as_str).unwrap_or_default();
    let tally = fantastic_ai::prices::Tally {
        input: u.prompt,
        output: u.output,
        ..fantastic_ai::prices::Tally::default()
    };
    let cost = book.prices_for(model).and_then(|p| {
        fantastic_ai::prices::cost_of(
            model,
            tally,
            fantastic_ai::prices::Tally::default(),
            &p,
            fantastic_ai::prices::cache_defaults_of(NAME),
        )
    });
    if let Some(m) = out.as_object_mut() {
        match cost {
            Some(c) => {
                m.insert("cost_usd".into(), json!(c.total()));
                m.extend(c.breakdown());
            }
            None => {
                m.insert("unpriced_models".into(), json!([model]));
            }
        }
    }
    out
}

/// The `usage` verb's doc.
/// `usage` — `reset: true` returns the counts, then zeroes them.
fn usage_reply(kernel: &Kernel, agent_id: &str, reset: bool) -> Value {
    let out = usage_now(kernel, agent_id);
    if reset {
        *usage_of(kernel, agent_id).lock().expect("usage poisoned") = Usage::default();
    }
    out
}

// ─── provider ───────────────────────────────────────────────────────────────

/// How a server names the thinking budget (#207): vllm sends
/// `thinking_token_budget`, strata `reasoning_budget_tokens`, llamacpp takes
/// no per-request budget (a server flag).
pub const DIALECTS: [&str; 3] = ["vllm", "strata", "llamacpp"];

struct VllmProvider {
    /// The kernel whose tables, budgets and counts this pass writes.
    kernel: Arc<Kernel>,
    agent_id: String,
    endpoint: String,
    model: String,
    /// The key reader, awaited before EACH request; `None` = no `credentials`
    /// on the record, no header.
    key: Arc<dyn KeySource>,
    max_tokens: i64,
    /// The record's `context_window`. vLLM counts the prompt AND the output against
    /// one window, so a cap the prompt leaves no room for is refused (HTTP 400). A
    /// pass whose `max_tokens` could overrun it — [`prompt_bound`] plus `max_tokens`
    /// past the window — sends NO max_tokens: vLLM then gives it exactly what the
    /// prompt leaves (a cap of nearly the whole window would be refused once a
    /// prompt is in it).
    /// The server's window.
    window: Option<i64>,
    kv_slots: i64,
    kv_overflow: String,
    /// how this server names the thinking budget (#207): vllm, strata or llamacpp
    dialect: String,
    kv_ttl: f64,
    /// The effective sampling: the chat's knobs over the defaults, plus any
    /// PASSTHROUGH knob the chat set.
    sampling: Map<String, Value>,
    /// The pass's thinking cap ([`fantastic_ai::record::thinking_cap`]); `None`, no cap.
    budget: Option<i64>,
    /// The pass's effort (#965); `None` sends none.
    effort: Option<Effort>,
    connect_timeout: f64,
    /// THE READ CLOCK: the longest the server may go without a byte, headers
    /// included — the record's `stream_idle_seconds`, else `read_timeout` (#177).
    read_clock: f64,
    report: ReportCell,
}

impl VllmProvider {
    /// The `thinking_token_budget` to send on a call bounded by `call_max`
    /// (`_budget_for`):
    ///
    /// - a MAIN pass sends its cap as it is when it is below `call_max` — the cap is
    ///   fitted below the chat's `max_tokens`, so it can fire;
    /// - otherwise (a main pass bounded at or below it by the server's window, or
    ///   any budget on a bounded SIDE CALL such as a fold summary) it is
    ///   `min(budget, call_max / 2)`, so at least half of the call's output is
    ///   left for the answer (a rule of thumb, not tuned) — a cap of 8192 on a ~2000-token
    ///   fold summary becomes 1000 instead of refusing the fold;
    /// - below [`BUDGET_FLOOR`] NO budget is sent at all: a few tokens of
    ///   thinking is no thinking — the model stops with thinking only and no
    ///   answer (a dead pass).
    fn budget_for(&self, call_max: i64, side_call: bool) -> Result<Option<i64>, ProviderError> {
        let Some(budget) = self.budget else {
            return Ok(None);
        };
        if !side_call && budget < call_max {
            return Ok(Some(budget));
        }
        let adapted = budget.min(call_max.div_euclid(2));
        if adapted < BUDGET_FLOOR {
            tracing::info!(
                "{NAME}: no thinking_token_budget for a call bounded by max_tokens={call_max} \
                 (half of it, {adapted}, is under the {BUDGET_FLOOR} floor)"
            );
            return Ok(None);
        }
        if adapted != budget {
            tracing::info!(
                "{NAME}: thinking_token_budget {budget} adapted to {adapted} for a call \
                 bounded by max_tokens={call_max}"
            );
        }
        Ok(Some(adapted))
    }

    fn body(
        &self,
        messages: &[Value],
        call_max: i64,
        side_call: bool,
    ) -> Result<Value, ProviderError> {
        let mut body = Map::new();
        body.insert("model".into(), json!(self.model));
        let sent = one_system_message(messages);
        let room = self
            .window
            .is_none_or(|w| call_max.saturating_add(prompt_bound(&sent)) <= w);
        body.insert("messages".into(), json!(sent));
        if side_call || room {
            body.insert("max_tokens".into(), json!(call_max));
        } // else: the rest of the window — see `window`
        body.insert("stream".into(), json!(true));
        // the final chunk carries usage (and an EMPTY choices array)
        body.insert("stream_options".into(), json!({"include_usage": true}));
        for key in SAMPLING_KEYS.into_iter().chain(PASSTHROUGH) {
            if let Some(v) = self.sampling.get(key).filter(|v| !v.is_null()) {
                body.insert(key.into(), v.clone());
            }
        }
        // THE EFFORT (#965): vLLM's reasoning control tops out at `high`
        if let Some(e) = self.effort {
            body.insert("reasoning_effort".into(), json!(e.at_most(Effort::High).name()));
        }
        let budget = self.budget_for(call_max, side_call)?;
        shared(&self.kernel)
            .last
            .lock()
            .expect("vllm budgets poisoned")
            .insert(self.agent_id.clone(), budget);
        if let Some(b) = budget {
            // the dialect's own name for the budget (#207); llamacpp takes none
            match self.dialect.as_str() {
                "strata" => body.insert("reasoning_budget_tokens".into(), json!(b)),
                "llamacpp" => None,
                _ => body.insert("thinking_token_budget".into(), json!(b)),
            };
        }
        Ok(Value::Object(body))
    }

    /// A failed request, said in words: what the socket error MEANS for a
    /// vLLM box.
    fn connection_error(&self, e: &reqwest::Error) -> ProviderError {
        classify(
            e.is_connect(),
            e.is_timeout(),
            &self.endpoint,
            self.connect_timeout,
            self.read_clock,
            None,
        )
    }
}

/// The socket error and every cause under it, said in one line — what a log
/// needs to tell a reset from a bad chunk from a timeout.
fn error_chain(e: &reqwest::Error) -> String {
    let mut text = e.to_string();
    let mut source = std::error::Error::source(e);
    while let Some(cause) = source {
        text.push_str(": ");
        text.push_str(&cause.to_string());
        source = cause.source();
    }
    text
}

/// The four connection-failure sentences, chosen from what the error IS.
fn classify(
    connect: bool,
    timeout: bool,
    endpoint: &str,
    connect_timeout: f64,
    read_clock: f64,
    cause: Option<&str>,
) -> ProviderError {
    // every branch here is the LINK failing, not the model or the request (#198)
    if connect && timeout {
        ProviderError::transport(format!(
            "{NAME}: no answer from {endpoint} within connect_timeout={}s — the \
             instance is STOPPED (its SYNs are dropped), or the tunnel/port is wrong",
            py_g(connect_timeout)
        ))
    } else if connect {
        ProviderError::transport(format!(
            "{NAME}: {endpoint} refused the connection — the host is up but vLLM is \
             not listening yet (it loads for ~75 s after boot), or the tunnel in front \
             of it is down"
        ))
    } else if timeout {
        // the same stall every stream backend reports (#177)
        ProviderError::transport(
            Stalled {
                idle_secs: read_clock,
            }
            .error(NAME, endpoint)
            .message,
        )
    } else {
        let why = cause.map(|c| format!(" (cause: {c})")).unwrap_or_default();
        ProviderError::transport(format!(
            "{NAME}: {endpoint} dropped the stream mid-answer — vLLM died or \
             restarted{why}; this pass is NOT complete"
        ))
    }
}

#[async_trait]
impl Provider for VllmProvider {
    fn model(&self) -> String {
        self.model.clone()
    }

    fn report(&self) -> ProviderReport {
        self.report.lock().expect("report poisoned").clone()
    }

    fn clear_prompt_tokens(&self) {
        let mut r = self.report.lock().expect("report poisoned");
        r.prompt_tokens = None;
        r.completion_tokens = None;
    }

    fn clear_stop_reason(&self) {
        self.report.lock().expect("report poisoned").stop_reason = None;
    }

    /// vllm and strata take the budget per request and end the thinking at it; llama.cpp
    /// takes it only as a server flag, so the harness cuts its stream (#782).
    fn enforces_thinking_budget(&self) -> bool {
        self.dialect != "llamacpp"
    }

    async fn chat(
        &self,
        messages: &[Value],
        max_tokens: Option<i64>,
    ) -> Result<ProviderStream, ProviderError> {
        // `max_tokens` bounds a side call (a fold summary); absent, the
        // chat's `max_tokens` (else the server's default) bounds the pass.
        let call_max = max_tokens.unwrap_or(self.max_tokens);
        // a per-call bound marks a SIDE CALL (a fold summary)
        let body = self.body(messages, call_max, max_tokens.is_some())?;
        // Admission BEFORE the request: a `reject` must not reach the GPU. A side
        // call is one request, not a conversation kept warm: it takes no slot, so
        // folds cannot fill the table (#184).
        let rotated = if max_tokens.is_some() {
            None
        } else {
            let key = conversation_key(messages);
            with_table(&self.kernel, &self.endpoint, |t| {
                t.admit(
                    &key,
                    self.kv_slots,
                    &self.kv_overflow,
                    self.kv_ttl,
                    monotonic(),
                )
            })?
        };
        if let Some(out) = rotated {
            tracing::info!("{NAME}: KV slot rotated — conversation {out} out");
        }

        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs_f64(self.connect_timeout))
            // after connect, one deadline per read
            .read_timeout(Duration::from_secs_f64(self.read_clock))
            .build()
            .map_err(|e| ProviderError::raised(format!("{NAME}: http client: {e}")))?;
        // THE KEY, read before EACH request :
        // none on the record ⇒ no `Authorization` header at all.
        let key = self
            .key
            .key(&self.endpoint)
            .await?
            .filter(|k| !k.is_empty());
        let mut req = client
            .post(format!("{}/chat/completions", self.endpoint))
            .json(&body);
        if let Some(key) = &key {
            req = req.bearer_auth(key);
        }
        let resp = req.send().await.map_err(|e| self.connection_error(&e))?;
        let status = resp.status();
        if status.as_u16() >= 400 {
            let detail: String = resp
                .text()
                .await
                .unwrap_or_default()
                .chars()
                .take(500)
                .collect();
            let why = if matches!(status.as_u16(), 401 | 403) {
                " — the door wants a key: name it in `credentials` ({store, ref})".to_string()
            } else {
                String::new()
            };
            // the shared classifier: a 5xx is the LINK (#198), a 401 or 404 no retry mends
            return Err(ProviderError::raised(format!(
                "{NAME}: {} answered HTTP {}{why}: {detail}",
                self.endpoint,
                status.as_u16()
            ))
            .for_status(status.as_u16()));
        }
        Ok(consume_sse(
            resp,
            Arc::clone(&self.report),
            usage_of(&self.kernel, &self.agent_id),
            self.endpoint.clone(),
            (self.connect_timeout, self.read_clock),
            // a MAIN pass (no per-call bound) must not end on a cut — see `end`
            max_tokens.is_none().then_some(call_max),
        ))
    }
}

/// The SSE body as a LIVE stream of tokens, per line.
/// A line a read split mid-JSON is reassembled by the buffer.
fn consume_sse(
    resp: reqwest::Response,
    report: ReportCell,
    usage: Arc<Mutex<Usage>>,
    endpoint: String,
    timeouts: (f64, f64),
    main_pass_max: Option<i64>,
) -> ProviderStream {
    let inner = resp.bytes_stream();
    let init = (
        inner,
        SseState::new(report, usage, endpoint, timeouts, main_pass_max),
        VecDeque::new(),
        false,
    );
    Box::pin(futures_util::stream::unfold(
        init,
        |(mut inner, mut st, mut pending, mut finished)| async move {
            loop {
                if let Some(ev) = pending.pop_front() {
                    return Some((ev, (inner, st, pending, finished)));
                }
                if finished {
                    return None;
                }
                let Some(chunk_res) = inner.next().await else {
                    // EOF without `[DONE]`: the same ending checks apply, and a
                    // last data line with no newline is still decoded.
                    finished = true;
                    match st.decode_buffered(true, &mut pending) {
                        Ok(_) => st.end(&mut pending),
                        Err(e) => pending.push_back(Err(e)),
                    }
                    continue;
                };
                match chunk_res {
                    Ok(bytes) => st.buf.extend_from_slice(&bytes),
                    Err(e) => {
                        finished = true;
                        if e.is_timeout() {
                            // the stall, said as every stream backend says it (#177)
                            pending.push_back(Err(classify(
                                false,
                                true,
                                &st.endpoint,
                                st.timeouts.0,
                                st.timeouts.1,
                                None,
                            )));
                        } else if st.saw_finish {
                            // vLLM already said the answer was finished; the body
                            // broke after that (a tunnel closing the socket on a
                            // clean completion). The answer is complete: end it as
                            // a clean close, and log what broke.
                            tracing::warn!(
                                "{NAME}: the stream from {} broke after its finish_reason — \
                                 the answer is complete: {}",
                                st.endpoint,
                                error_chain(&e)
                            );
                            // the cut tail may be half a line: it is ignored, not an error
                            if let Err(tail) = st.decode_buffered(true, &mut pending) {
                                tracing::warn!("{NAME}: ignoring the cut tail: {}", tail.message);
                            }
                            st.end(&mut pending);
                        } else {
                            // a failure before the finish: said in words, no closing
                            // marker (the failure leaves the stream at once)
                            pending.push_back(Err(classify(
                                false,
                                false,
                                &st.endpoint,
                                st.timeouts.0,
                                st.timeouts.1,
                                Some(&error_chain(&e)),
                            )));
                        }
                        continue;
                    }
                }
                match st.decode_buffered(false, &mut pending) {
                    Ok(false) => {}
                    Ok(true) => {
                        finished = true;
                        st.end(&mut pending);
                    }
                    Err(e) => {
                        finished = true;
                        pending.push_back(Err(e));
                    }
                }
            }
        },
    ))
}

/// Per-line SSE decode state — the buffer, the per-PASS thought span, and
/// whether vLLM ever said the answer was finished.
struct SseState {
    buf: Vec<u8>,
    wrap: ThinkWrap,
    report: ReportCell,
    /// The agent's counts; the reply's final `usage` chunk adds to them (#192).
    usage: Arc<Mutex<Usage>>,
    saw_finish: bool,
    endpoint: String,
    timeouts: (f64, f64),
    /// `Some(bound)` on a MAIN pass (the record's `max_tokens`), where a cut
    /// is a failure; `None` on a bounded side call, where it is the answer.
    main_pass_max: Option<i64>,
}

impl SseState {
    fn new(
        report: ReportCell,
        usage: Arc<Mutex<Usage>>,
        endpoint: String,
        timeouts: (f64, f64),
        main_pass_max: Option<i64>,
    ) -> Self {
        Self {
            buf: Vec::new(),
            wrap: ThinkWrap::new(fantastic_ai::grammar::Grammar::shipped()),
            report,
            usage,
            saw_finish: false,
            endpoint,
            timeouts,
            main_pass_max,
        }
    }

    /// Decode every complete line in the buffer; with `tail`, also the rest of
    /// the buffer, which has no newline yet. `Ok(true)` = `[DONE]`: the stream
    /// is over.
    fn decode_buffered(
        &mut self,
        tail: bool,
        out: &mut VecDeque<Result<ProviderEvent, ProviderError>>,
    ) -> Result<bool, ProviderError> {
        while let Some(nl) = self.buf.iter().position(|b| *b == b'\n') {
            let line_bytes: Vec<u8> = self.buf.drain(..=nl).collect();
            let line = String::from_utf8_lossy(&line_bytes[..line_bytes.len() - 1])
                .trim_end_matches('\r')
                .to_string();
            if self.decode_line(&line, out)? {
                return Ok(true);
            }
        }
        if tail && !self.buf.is_empty() {
            let rest = std::mem::take(&mut self.buf);
            let line = String::from_utf8_lossy(&rest)
                .trim_end_matches('\r')
                .to_string();
            return self.decode_line(&line, out);
        }
        Ok(false)
    }

    /// Decode ONE line. `Ok(true)` = `[DONE]`: the stream is over.
    fn decode_line(
        &mut self,
        line: &str,
        out: &mut VecDeque<Result<ProviderEvent, ProviderError>>,
    ) -> Result<bool, ProviderError> {
        // anything that is not a `data:` line (a blank separator, a `:`
        // keep-alive) carries nothing
        let Some(rest) = line.strip_prefix("data:") else {
            return Ok(false);
        };
        let data = rest.trim();
        if data == "[DONE]" {
            return Ok(true);
        }
        if data.is_empty() {
            return Ok(false);
        }
        // A malformed line fails — the pass fails.
        let obj: Value = serde_json::from_str(data).map_err(|e| ProviderError {
            message: e.to_string(),
            kind: "JSONDecodeError",
            class: fantastic_ai::provider::ErrorClass::Pass,
        })?;
        // An `{"error": {..}}` chunk after the 200 is a failed pass, with its own message (issue #945).
        if let Some(err) = obj.get("error").filter(|e| e.is_object()) {
            return Err(ProviderError::in_stream_error("vllm: stream error", err));
        }
        // `usage.prompt_tokens` and a `length` finish → `max_tokens`
        fantastic_ai::think::note_openai_usage(&obj, &self.report);
        if let Some(u) = obj.get("usage").filter(|u| u.is_object()) {
            let n = |k: &str| u.get(k).and_then(Value::as_i64).unwrap_or(0);
            let mut counts = self.usage.lock().expect("usage poisoned");
            counts.requests += 1;
            counts.prompt += n("prompt_tokens");
            counts.output += n("completion_tokens");
        }
        let Some(choice) = obj
            .get("choices")
            .and_then(Value::as_array)
            .and_then(|c| c.first())
        else {
            return Ok(false); // the usage-only final chunk
        };
        if choice.get("finish_reason").is_some_and(|f| !f.is_null()) {
            self.saw_finish = true;
        }
        let mut delta = choice
            .get("delta")
            .filter(|d| d.is_object())
            .cloned()
            .unwrap_or_else(|| json!({}));
        // `reasoning_content` or, in some vLLM versions, `reasoning` — the
        // shared decoder reads the first spelling, so the second is folded in.
        let has_rc = delta
            .get("reasoning_content")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty());
        if !has_rc {
            if let Some(r) = delta.get("reasoning").cloned() {
                delta["reasoning_content"] = r;
            }
        }
        for piece in decode_openai_delta(&delta, &mut self.wrap) {
            out.push_back(Ok(ProviderEvent::Token(piece)));
        }
        Ok(false)
    }

    /// The stream is over: close an open thought span, then refuse a stream
    /// vLLM never finished — the text so far must never read as an answer.
    fn end(&mut self, out: &mut VecDeque<Result<ProviderEvent, ProviderError>>) {
        if let Some(m) = self.wrap.close_marker() {
            out.push_back(Ok(ProviderEvent::Token(m.to_string())));
        }
        if !self.saw_finish {
            out.push_back(Err(ProviderError::transport(format!(
                "{NAME}: the stream from {} ended without a finish_reason — vLLM died \
                 mid-answer; this pass is NOT complete",
                self.endpoint
            ))));
            return;
        }
        // A CUT: a BOUNDED SIDE CALL (a fold summary, which passed its own
        // `max_tokens`) that stopped at its bound got what it asked for — an
        // answer; its caller reads the stop reason. A MAIN pass that hit the
        // record's `max_tokens` did not finish, and returned as if it had, it
        // parses as a truncated envelope (or, on vLLM, a pass of pure
        // thinking) and the chain dies downstream with the cause hidden — so it
        // fails, naming the cut. Same contract as every other backend.
        let cut = self
            .report
            .lock()
            .expect("report poisoned")
            .stop_reason
            .as_deref()
            == Some("max_tokens");
        if let (true, Some(bound)) = (cut, self.main_pass_max) {
            out.push_back(Err(ProviderError::raised(format!(
                "{NAME}: the pass was cut at max_tokens={bound} (finish_reason=length) — \
                 it did not finish; raise the chat's max_tokens, or lower \
                 its effort"
            ))));
        }
    }
}

// ─── the record ─────────────────────────────────────────────────────────────

/// A count the pass runs on — set on the provider's record, or read from the server
/// before the pass ([`server::resolve`]); fails the pass loud otherwise.
fn required_int(meta: &Map<String, Value>, key: &str) -> Result<i64, ProviderError> {
    match meta.get(key).and_then(Value::as_i64) {
        Some(n) => Ok(n),
        None => Err(ProviderError::value_error(format!(
            "{NAME}: `{key}` is not on the agent record, a positive int, and was not read \
             from the server (update_agent <id> {key}=…)"
        ))),
    }
}

/// The effective sampling — only the knobs the pass sets (the calling chat's, laid over
/// the provider's record by `complete`), then any PASSTHROUGH knob the chat set. Nothing is
/// defaulted here: an unset knob is left to the server.
fn sampling(meta: &Map<String, Value>) -> Map<String, Value> {
    let mut eff = Map::new();
    for k in SAMPLING_KEYS {
        if let Some(v) = meta.get(k).filter(|v| !v.is_null()) {
            eff.insert(k.to_string(), v.clone());
        }
    }
    for k in PASSTHROUGH {
        if let Some(v) = meta.get(k).filter(|v| !v.is_null()) {
            eff.insert(k.to_string(), v.clone());
        }
    }
    eff
}

/// A seconds field of the record (declared positive, with its default, in [`VllmRecord`]).
pub(crate) fn seconds(meta: &Map<String, Value>, key: &str) -> f64 {
    RECORD
        .get(meta, key)
        .and_then(|v| v.as_f64())
        .expect("a seconds field declares its default")
}

/// The read clock (#177): the record's `stream_idle_seconds` when it names one,
/// else the `read_timeout` the backend has always read — the same per-read bound
/// under the name every stream backend shares. Its default stays `read_timeout`:
/// a vLLM server may take well over a minute to prefill before its first byte.
fn read_clock_of(meta: &Map<String, Value>, read_timeout: f64) -> f64 {
    meta.get("stream_idle_seconds")
        .and_then(Value::as_f64)
        .unwrap_or(read_timeout)
}

/// How this backend reads its key: optional (a keyless local server).
const KEYS: fantastic_ai::remote_provider::Keys =
    fantastic_ai::remote_provider::Keys { backend: NAME, required: false };

/// [`build_provider`] from a record (`complete` lays the pass's `model` over the agent's)
/// and the key read for the pass.
fn build_provider_with(
    kernel: &Arc<Kernel>,
    agent_id: &AgentId,
    meta: Map<String, Value>,
    key: Arc<dyn KeySource>,
) -> Arc<dyn Provider> {
    match configure(kernel, agent_id, &meta, key) {
        Ok(p) => Arc::new(p),
        Err(e) => Arc::new(Unconfigured(e)),
    }
}

fn configure(
    kernel: &Arc<Kernel>,
    agent_id: &AgentId,
    meta: &Map<String, Value>,
    key: Arc<dyn KeySource>,
) -> Result<VllmProvider, ProviderError> {
    let sampling = sampling(meta);
    let budget = thinking_cap(meta);
    let Some(kv_overflow) = meta.get("kv_overflow").and_then(Value::as_str) else {
        return Err(ProviderError::value_error(format!(
            "{NAME}: `kv_overflow` is not on the agent record (update_agent <id> kv_overflow=…)"
        )));
    };
    let dialect = meta
        .get("server_dialect")
        .and_then(Value::as_str)
        .unwrap_or("vllm")
        .to_string();
    let window = required_int(meta, "context_window")?;
    // the chat's output budget, else the server's default for it: 260000, never above the
    // window (#495); a chat with no max_tokens has no thinking cap (#860)
    let max_tokens = meta
        .get("max_tokens")
        .and_then(Value::as_i64)
        .unwrap_or_else(|| default_max_tokens(window));
    Ok(VllmProvider {
        kernel: Arc::clone(kernel),
        agent_id: agent_id.as_str().to_string(),
        endpoint: helpers::required_meta(meta, "endpoint", NAME)?
            .trim_end_matches('/')
            .to_string(),
        model: helpers::required_meta(meta, "model", NAME)?,
        key,
        max_tokens,
        window: Some(window),
        kv_slots: required_int(meta, "kv_slots")?,
        kv_overflow: kv_overflow.to_string(),
        dialect,
        kv_ttl: seconds(meta, "kv_ttl"),
        sampling,
        budget,
        effort: effort_of(meta),
        connect_timeout: seconds(meta, "connect_timeout"),
        read_clock: read_clock_of(meta, seconds(meta, "read_timeout")),
        report: ReportCell::default(),
    })
}

/// `reflect` — ai-core's shared base body, then the extra: the
/// usage, the timeouts and the endpoint's shared KV session table, so one reflect
/// shows how many conversations are live. The sampling is each chat's (#632).
fn reflect_reply(agent_id: &AgentId, kernel: &Kernel) -> Value {
    let mut out = verbs::reflect_base(agent_id, kernel, MAN, CFG.model_window);
    let meta = helpers::agent_meta(agent_id, kernel);
    let secs = |key: &str| seconds(&meta, key);
    out.insert("usage".into(), usage_now(kernel, agent_id.as_str()));
    // what the last pass actually SENT (the default adapts to small calls)
    let last = shared(kernel)
        .last
        .lock()
        .expect("vllm budgets poisoned")
        .get(agent_id.as_str())
        .copied()
        .flatten();
    out.insert("last_thinking_budget".into(), json!(last));
    out.insert("connect_timeout".into(), json!(secs("connect_timeout")));
    out.insert("read_timeout".into(), json!(secs("read_timeout")));
    let mut kv = Map::new();
    kv.insert(
        "slots".into(),
        meta.get("kv_slots").cloned().unwrap_or(Value::Null),
    );
    kv.insert(
        "overflow".into(),
        meta.get("kv_overflow").cloned().unwrap_or(Value::Null),
    );
    kv.insert("ttl".into(), json!(secs("kv_ttl")));
    // shared by every vllm_backend agent on the same endpoint
    if let Some(endpoint) = meta.get("endpoint").and_then(Value::as_str) {
        kv.extend(with_table(kernel, endpoint, |t| t.view()));
    }
    out.insert("kv".into(), Value::Object(kv));
    out.insert(
        "server_dialect".into(),
        json!(meta
            .get("server_dialect")
            .and_then(Value::as_str)
            .unwrap_or("vllm")),
    );
    Value::Object(out)
}

/// Refuse a write this backend cannot honour, AT THE WRITE, naming the legal
/// set — checks the MERGED state.
#[must_use]
pub fn validate(meta: &Map<String, Value>, record: &Map<String, Value>) -> Option<String> {
    let mut merged = record.clone();
    for (k, v) in meta {
        merged.insert(k.clone(), v.clone());
    }
    let endpoint = merged.get("endpoint").and_then(Value::as_str).unwrap_or("");
    if merged.get("kv_slots").is_none_or(Value::is_null)
        && !endpoint.trim().is_empty()
        && server::metrics_url(&merged).is_none()
    {
        return Some(format!(
            "kv_slots is left to the server, but the endpoint '{endpoint}' does not end in \
             /v1, so its metrics page is not known — set metrics_url (the server's /metrics \
             page) or kv_slots"
        ));
    }
    None
}

/// What happens when all slots are live.
#[derive(Debug, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum KvOverflow {
    /// The least-recently-used conversation rotates out.
    Evict,
    /// The newcomer is refused.
    Reject,
}

/// How a server names things.
#[derive(Debug, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ServerDialect {
    /// vllm sends thinking_token_budget.
    Vllm,
    /// strata sends reasoning_budget_tokens.
    Strata,
    /// llamacpp takes no per-request budget (a server flag).
    Llamacpp,
}

/// The fields a vllm_backend record carries.
#[derive(Debug, JsonSchema)]
pub struct VllmRecord {
    /// The vLLM server's /v1 URL.
    #[schemars(length(min = 1))]
    pub endpoint: String,
    /// The served model name; left out, read from the server before a pass and written here.
    pub model: Option<String>,
    /// The server's window (tokens); left out, read from the server (max_model_len).
    #[schemars(range(min = 1))]
    pub context_window: Option<i64>,
    /// How many conversations may be live on the endpoint; left out, read from the server (floor of kv_cache_max_concurrency on metrics_url).
    #[schemars(range(min = 1))]
    pub kv_slots: Option<i64>,
    /// The server's Prometheus page, read for kv_slots; left out, the endpoint with /v1 replaced by /metrics.
    #[schemars(regex(pattern = r"^\s*https?://"))]
    pub metrics_url: Option<String>,
    /// All slots live: evict (the least-recently-used rotates out) or reject (the newcomer is refused).
    pub kv_overflow: KvOverflow,
    /// How this server names things — set explicitly, never guessed.
    pub server_dialect: Option<ServerDialect>,
    /// Seconds an idle conversation keeps its slot.
    #[schemars(schema_with = "kv_ttl_seconds", default = "default_kv_ttl")]
    pub kv_ttl: Option<f64>,
    /// Seconds to reach the server.
    #[schemars(schema_with = "connect_timeout_seconds", default = "default_connect_timeout")]
    pub connect_timeout: Option<f64>,
    /// Seconds to wait on a generation.
    #[schemars(schema_with = "read_timeout_seconds", default = "default_read_timeout")]
    pub read_timeout: Option<f64>,
    /// The read clock on the answer stream: seconds with no byte from the server (headers included) before the pass is judged stalled; default read_timeout.
    #[schemars(schema_with = "fantastic_ai::record::positive_seconds")]
    #[serde(default)]
    pub stream_idle_seconds: Option<f64>,
    /// The door's key, when it wants one — absent = no Authorization header.
    pub credentials: Option<Credentials>,
    /// The memory store agent that keeps this agent's settings (e.g. a ram_store).
    pub memory_store_id: String,
    /// The models this provider lists.
    pub models: Option<Vec<String>>,
    /// USD per million tokens by model: {<model>: {input, output, cache_read?, cache_write_5m?}}; a model with no entry is unpriced (never $0).
    pub prices: Option<std::collections::BTreeMap<String, fantastic_ai::record::ModelPrice>>,
    /// How the conversation is kept in the model's view.
    pub caching: Option<fantastic_ai::record::CachingMode>,
    /// Which of our own call forms a model with no native dialect is written in: `json` (absent) or `xml`.
    pub call_form: Option<fantastic_ai::record::CallForm>,
}

fn default_kv_ttl() -> Option<f64> {
    Some(KV_TTL)
}

fn kv_ttl_seconds(_gen: &mut schemars::gen::SchemaGenerator) -> schemars::schema::Schema {
    fantastic_ai::record::positive_seconds_of(KV_TTL)
}

fn default_connect_timeout() -> Option<f64> {
    Some(CONNECT_TIMEOUT)
}

fn connect_timeout_seconds(_gen: &mut schemars::gen::SchemaGenerator) -> schemars::schema::Schema {
    fantastic_ai::record::positive_seconds_of(CONNECT_TIMEOUT)
}

fn default_read_timeout() -> Option<f64> {
    Some(READ_TIMEOUT)
}

fn read_timeout_seconds(_gen: &mut schemars::gen::SchemaGenerator) -> schemars::schema::Schema {
    fantastic_ai::record::positive_seconds_of(READ_TIMEOUT)
}

fantastic_kernel::record!(texts: crate::SCHEMA_TEXTS; VllmRecord);

/// The agent's token usage since its kernel started: requests, prompt_tokens, output_tokens.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UsageVerb {
    /// `true` returns the counts, then zeroes them.
    pub reset: Option<bool>,
}

mod declared {
    use super::UsageVerb;
    use fantastic_ai::declared::{Boot, Capabilities, Complete, Models, SetDefaultModel};

    fantastic_kernel::verbs! {
        texts: crate::SCHEMA_TEXTS;
        "boot" => Boot,
        "complete" => Complete,
        "capabilities" => Capabilities,
        "models" => Models,
        "set_default_model" => SetDefaultModel,
        "usage" => UsageVerb,
    }
}

/// What the bundle is for — its one short man text.
const MAN: &str = include_str!("res/man.txt");

/// The vLLM backend bundle.
pub struct VllmBundle;

#[async_trait]
impl Handler for VllmBundle {
    type Call = declared::Call;

    fn name(&self) -> &str {
        NAME
    }

    fn man(&self) -> &'static str {
        MAN
    }

    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        declared::VERBS
    }

    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        &RECORD
    }

    fn validate_meta(
        &self,
        meta: &Map<String, Value>,
        record: &Map<String, Value>,
    ) -> Option<String> {
        validate(meta, record)
    }

    /// The default model and the listed models (`fantastic_ai::PROVIDER_RATATUI`).
    fn ratatui(&self, _record: &Map<String, Value>) -> Option<String> {
        Some(fantastic_ai::PROVIDER_RATATUI.to_string())
    }

    async fn handle(
        &self,
        agent_id: &AgentId,
        call: Self::Call,
        kernel: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        use declared::Call;
        let reply = match call {
            Call::Reflect(_) => {
                fantastic_ai::remote_provider::reflect_verb(agent_id, kernel, reflect_reply(agent_id, kernel), fantastic_ai::steps::deferred(kernel)).await;
                Value::Null
            }
            Call::Capabilities(_) => {
                fantastic_ai::remote_provider::capabilities_verb(agent_id, kernel, fantastic_ai::steps::deferred(kernel)).await;
                Value::Null
            }
            Call::Boot(_) => verbs::boot(agent_id, kernel).await,
            Call::UsageVerb(a) => usage_reply(kernel, agent_id.as_str(), a.reset == Some(true)),
            Call::Complete(a) => {
                // A verb that runs a pass first reads what the record leaves to the server
                // (with the key read for it, a step); a server that does not answer
                // refuses the verb, naming the field.
                let (id, k) = (agent_id.clone(), Arc::clone(kernel));
                let prepare: fantastic_ai::remote_provider::Prepare = Box::new(move |key, args, _chosen| {
                    Box::pin(async move {
                        server::resolve(&id, &k, key.as_ref())
                            .await
                            .map(|write| fantastic_ai::remote_provider::Prepared { args, write })
                    })
                });
                let (id, k2) = (agent_id.clone(), Arc::clone(kernel));
                fantastic_ai::remote_provider::complete_verb(
                    agent_id,
                    a,
                    kernel,
                    Some(KEYS),
                    Some(prepare),
                    move |m, key| build_provider_with(&k2, &id, m, key),
                    fantastic_ai::steps::deferred(kernel),
                )
                .await;
                Value::Null
            }
            Call::Models(_) => {
                fantastic_ai::remote_provider::models_verb(
                    agent_id,
                    kernel,
                    Some(KEYS),
                    fantastic_ai::remote_provider::NO_LIVE,
                    fantastic_ai::steps::deferred(kernel),
                )
                .await;
                Value::Null
            }
            Call::SetDefaultModel(a) => {
                fantastic_ai::remote_provider::set_default_verb(
                    agent_id,
                    &a,
                    kernel,
                    fantastic_ai::steps::deferred(kernel),
                )
                .await;
                Value::Null
            }
        };
        Ok((!reply.is_null()).then_some(reply))
    }

    /// An image's bytes for a request (#622): a `complete` with `image`, the bytes the
    /// body at `data`, kept for the `complete` of its `rid`
    /// ([`fantastic_ai::image_bytes::on_binary`]). Every other call is `handle`'s.
    async fn handle_binary(
        &self,
        agent_id: &AgentId,
        call: Self::Call,
        body: Option<fantastic_kernel::outcome::Blob>,
        kernel: &Arc<Kernel>,
    ) -> Result<(Reply, Option<fantastic_kernel::outcome::Blob>), BundleError> {
        if let declared::Call::Complete(a) = &call {
            let image = a.image.as_ref();
            if let Some(r) = fantastic_ai::image_bytes::on_binary(kernel, agent_id.as_str(), NAME, &a.rid, image, body) {
                return Ok((Some(r), None));
            }
        }
        Ok((Handler::handle(self, agent_id, call, kernel).await?, None))
    }

    async fn on_delete(&self, agent_id: &AgentId, kernel: &Arc<Kernel>) -> Result<(), BundleError> {
        verbs::on_delete(agent_id, kernel).await;
        let shared = shared(kernel);
        shared
            .last
            .lock()
            .expect("vllm budgets poisoned")
            .remove(agent_id.as_str());
        // this agent's counts go with it: an id re-created later starts clean
        shared
            .usage
            .lock()
            .expect("usage table poisoned")
            .remove(agent_id.as_str());
        Ok(())
    }

    async fn on_cancel(
        &self,
        agent_id: &AgentId,
        task_id: &TaskId,
        kernel: &Arc<Kernel>,
    ) -> Result<(), BundleError> {
        verbs::on_cancel(agent_id, &task_id.0.to_string(), kernel).await
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod tests_server;

/// The descriptions of this crate's verb and record schemas, by key (#760).
pub(crate) static SCHEMA_TEXTS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/schema.txt"));
