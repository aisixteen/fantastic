//! anthropic_backend — an LLM agent over Anthropic's Messages API. Every
//! refusal text and reflect key is fixed here.
//!
//! `POST {endpoint}` (the record's Messages URL) with `stream: true`. NO native
//! tools: no `tools` array is sent; ai-core reads the calls out of the finished
//! text through the dialect layer, as for every backend.
//!
//! - ONE `system` string, top level — every system message joined; `messages` holds
//!   only `user` / `assistant`, consecutive messages of one role merged.
//! - `max_tokens` on every request (the API requires it): the calling chat's (#632;
//!   capped by the model entry's own maximum, #940; left out, that maximum, [`server`]), or a side call's
//!   own bound. `temperature` is the chat's too, sent only when it sets one.
//! - THE EFFORT (#965): the pass's effort (the calling chat's, or a helper's `low`) is sent
//!   as `output_config.effort`, one to one; no effort, none is sent. The thinking MODE is
//!   the provider's `thinking_display` (adaptive thinking, shown or hidden).
//! - THE THOUGHT CHANNEL: every `thinking` (or `redacted_thinking`) content block is
//!   thinking, whatever the display (#973): its `<think>` opens at the block's
//!   `content_block_start` and its `</think>` closes at its `content_block_stop`, so a
//!   model thinking by itself with no text shown is seen thinking. With adaptive thinking
//!   shown (`thinking_display: summarized`), its `thinking_delta`s stream inside, wrapped
//!   once.
//! - The SSE stream ends with `message_stop`; a stream that ends without it did not
//!   finish. An `error` event is raised with the API's own type and message.
//! - THE KEY: the record's optional `credentials` ref, sent as `x-api-key` (with
//!   `anthropic-version`); none, no key header.
//! - CACHING: the backend forwards the agent's marks. A message carrying `cache_mark`
//!   gets an ephemeral `cache_control` at the end of its text. A marked system message
//!   makes `system` one marked text block. The backend adds no mark of its own and
//!   reads no caching mode, so it sends at most the four the agent places. With no
//!   mark, the body is the plain one.
//! - USAGE: each stream's token counts accumulate into the agent's [`Usage`], side
//!   calls included. The counts persist: every change rewrites the agent's own
//!   `usage.json` with the running total, so a restart keeps them (#308); a total that
//!   file does not hold (no dir, a refused write) goes to the params store. The
//!   `usage` verb and `reflect` read them.

#![deny(missing_docs)]

use async_trait::async_trait;
use fantastic_ai::caching;
use fantastic_ai::credentials::KeySource;
use fantastic_ai::prices::{Cost, PriceBook, Prices, Tally};
use fantastic_ai::provider::{
    stream_idle_of, within, Provider, ProviderError, ProviderEvent, ProviderReport, ProviderStream,
    ReportCell, Unconfigured,
};
use fantastic_ai::record::{effort_of, Credentials, Effort};
use fantastic_ai::think::ThinkWrap;
use fantastic_ai::usage_file::Sidecar;
use fantastic_ai::USAGE_KEYS;
use fantastic_ai::{agent_loop::BackendConfig, helpers, verbs};
use fantastic_kernel::bundle::{BundleError, Handler, Reply};
use fantastic_kernel::{AgentId, Item, Kernel, Status, TaskId};
use futures_util::StreamExt;
use schemars::JsonSchema;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub mod server;

/// The handler module id a record names to select this bundle.
pub const HANDLER_MODULE: &str = "anthropic_backend.tools";

/// The name every refusal carries.
const NAME: &str = "anthropic_backend";

/// The API version every request names.
pub const ANTHROPIC_VERSION: &str = "2023-06-01";
/// Seconds to reach the API. The stream has no read clock: the pass's one bound is
/// ai-core's send timeout.
pub const CONNECT_TIMEOUT: f64 = 15.0;

const CFG: BackendConfig = BackendConfig {
    name: NAME,
    model_window: fantastic_ai::constants::DEFAULT_CONTEXT_WINDOW,
};

/// ai-core's messages → (`system`, the user/assistant messages): every system message
/// joins the one `system` string; consecutive messages of one role merge, blank-line
/// separated. The cache marks are not read: see [`to_wire`].
#[must_use]
pub fn to_messages(messages: &[Value]) -> (String, Vec<Value>) {
    let (system, _, messages) = to_wire(messages, false);
    (system, messages)
}

/// ai-core's messages → (`system`, whether a non-empty system message carried
/// `cache_mark`, the messages as the request sends them). `marks` reads `cache_mark`; off,
/// it is ignored and the messages are the plain merged strings.
///
/// With `marks`, a merged message whose rows carry flags is cut into text blocks at the
/// end of each flagged row's text, so the marker lands there, not at the end of the
/// merged message. The block texts concatenate to the merged string exactly: the blank
/// line that joins two rows opens the next block, and is never dropped. The one
/// exception is a trailing blank line with no row after it, which closes the block
/// before it (see [`cut_blocks`]), so that marker sits a blank line after its text.
///
/// A message may carry `images`: its image parts (`{type: "image", ref, media_type, ..}`),
/// each with its bytes as base64 under `data`, given to it by the pass from the binary path
/// ([`fantastic_ai::image_bytes`]). Each becomes a base64 image block placed before the
/// text of that message, and the message's `content` is then the array of blocks. A
/// message with no image renders exactly as before.
fn to_wire(messages: &[Value], marks: bool) -> (String, bool, Vec<Value>) {
    let mut system_marked = false;
    let mut systems: Vec<String> = Vec::new();
    let mut merged: Vec<(String, Vec<Row>)> = Vec::new();
    for m in messages {
        let role = m.get("role").and_then(Value::as_str).unwrap_or("");
        let content = match m.get("content") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Null) | None => String::new(),
            Some(v) => fantastic_ai::helpers::shown(v),
        };
        let marked = marks && m.get(caching::CACHE_MARK).and_then(Value::as_bool) == Some(true);
        let blocks = if role == "system" {
            Vec::new()
        } else {
            image_blocks(m)
        };
        match role {
            "system" => {
                if !content.is_empty() {
                    system_marked |= marked;
                    systems.push(content);
                }
            }
            "user" | "assistant" => match merged.last_mut() {
                Some((r, rows)) if r == role => rows.push((content, marked, blocks)),
                _ => merged.push((role.to_string(), vec![(content, marked, blocks)])),
            },
            _ => {}
        }
    }
    let merged = merged
        .into_iter()
        .map(|(role, rows)| json!({"role": role, "content": message_content(&rows)}))
        .collect();
    (systems.join("\n\n"), system_marked, merged)
}

/// One row of a merged message: its text, whether it carries `cache_mark`, its image blocks.
type Row = (String, bool, Vec<Value>);

/// One merged message's `content`: the plain string when no row in it is flagged, else
/// its text blocks, the marked ones carrying the cache marker. A message with an image
/// is always the array of blocks: each image row opens a run that starts with its
/// image blocks, then its text (and the rows after it up to the next image row).
fn message_content(rows: &[Row]) -> Value {
    if rows.iter().any(|(_, _, imgs)| !imgs.is_empty()) {
        let mut out: Vec<Value> = Vec::new();
        let mut run: Vec<(String, bool)> = Vec::new();
        for (text, marked, imgs) in rows {
            if !imgs.is_empty() {
                out.extend(text_blocks(&std::mem::take(&mut run), false));
                out.extend(imgs.iter().cloned());
            }
            run.push((text.clone(), *marked));
        }
        out.extend(text_blocks(&run, false));
        return Value::Array(out);
    }
    let rows: Vec<(String, bool)> = rows.iter().map(|(t, m, _)| (t.clone(), *m)).collect();
    if !rows.iter().any(|(_, m)| *m) {
        let plain: Vec<&str> = rows.iter().map(|(t, _)| t.as_str()).collect();
        return json!(plain.join("\n\n"));
    }
    Value::Array(text_blocks(&rows, true))
}

/// A run of rows as text blocks, the marked ones carrying the cache marker. A blank
/// block is left out unless `keep_blank`: the API refuses a whitespace-only text block.
fn text_blocks(rows: &[(String, bool)], keep_blank: bool) -> Vec<Value> {
    if rows.is_empty() {
        return Vec::new();
    }
    cut_blocks(rows)
        .into_iter()
        .filter(|(text, _)| keep_blank || !text.trim().is_empty())
        .map(|(text, marked)| {
            let mut block = json!({"type": "text", "text": text});
            if marked {
                block["cache_control"] = cache_control();
            }
            block
        })
        .collect()
}

/// The image blocks of `message`, in order: `{"type":"image","source":{"type":"base64",
/// "media_type":…,"data":…}}`, one for each image part that carries its bytes
/// ([`fantastic_ai::image_bytes::parts`]).
fn image_blocks(message: &Value) -> Vec<Value> {
    fantastic_ai::image_bytes::parts(message)
        .into_iter()
        .map(|(media, data)| json!({"type": "image", "source": {"type": "base64", "media_type": media, "data": data}}))
        .collect()
}

/// What this backend keeps for the agents of ONE kernel ([`Kernel::extension`]): two
/// kernels in one process never see each other's images, counts or budgets.
#[derive(Default)]
pub(crate) struct Shared {
    /// Each agent's counts since this kernel booted, keyed by id: the provider adds to
    /// it, the verbs read it (`usage_since_boot`).
    usage: Mutex<HashMap<String, Arc<Mutex<Usage>>>>,
    /// Each agent's counts from before this kernel, keyed by id: loaded once from its
    /// sidecar, the base the since-boot counts add to.
    base: Mutex<HashMap<String, Arc<Mutex<Usage>>>>,
    /// The model's output maximum read from the API (the budget of a chat that names no
    /// `max_tokens`, the cap of one that names a max), by [`server::kept_key`]: provider,
    /// endpoint, model and thinking budget; the API is asked once per kernel.
    budgets: Mutex<HashMap<String, i64>>,
}

/// This backend's state on `kernel`.
pub(crate) fn shared(kernel: &Kernel) -> Arc<Shared> {
    kernel.extension::<Shared>("anthropic.state")
}

/// A merged message cut at the end of each flagged row: `(block text, ends a flagged
/// row)`. A flagged row with no text (empty) opens no block of its own and carries no
/// marker; its text is none, so nothing is lost by it. A cut also needs the block so
/// far to hold text, so no cut block is blank: the API refuses a whitespace-only text
/// block. A flagged row whose text is only whitespace, reached while the block is
/// still blank (it opens its message or follows blank rows), therefore carries no marker
/// either; its text joins the block that follows it. The tail after the last cut can
/// be blank separators only (a flagged row followed by empty rows): those separators
/// join the block before them. The marker then sits after the blank line that followed
/// the flagged row, not on its last character; the bytes are unchanged.
fn cut_blocks(rows: &[(String, bool)]) -> Vec<(String, bool)> {
    let mut out: Vec<(String, bool)> = Vec::new();
    let mut cur = String::new();
    for (i, (text, marked)) in rows.iter().enumerate() {
        if i > 0 {
            cur.push_str("\n\n");
        }
        cur.push_str(text);
        if *marked && !text.is_empty() && !cur.trim().is_empty() {
            out.push((std::mem::take(&mut cur), true));
        }
    }
    if !cur.trim().is_empty() || out.is_empty() {
        out.push((cur, false));
    } else if let Some((last, _)) = out.last_mut() {
        last.push_str(&cur);
    }
    out
}

/// The cache marker a cached request sends: the 5-minute ephemeral TTL, the only one.
fn cache_control() -> Value {
    json!({"type": "ephemeral"})
}

/// `round(0.9 * cache_read - 0.25 * cache_write)` in full-price input tokens: a read
/// costs 0.1x the base input price, a write 1.25x. Exact integer arithmetic, halves
/// to even, so every runtime agrees. May be negative.
#[must_use]
pub fn saved_tokens(cache_read: i64, cache_write: i64) -> i64 {
    let n = 18 * cache_read - 5 * cache_write;
    let (mut q, r) = (n.div_euclid(20), n.rem_euclid(20));
    if 2 * r > 20 || (2 * r == 20 && q.rem_euclid(2) == 1) {
        q += 1;
    }
    q
}

/// One agent's token counts: since this kernel process booted (RAM), or the running
/// total a sidecar carries. `input` is the uncached remainder; the two cache counts
/// are what the API reports for the prompt.
#[derive(Default)]
struct Usage {
    requests: i64,
    input: i64,
    cache_write: i64,
    cache_write_1h: i64,
    cache_read: i64,
    output: i64,
    /// Requests whose prompt was over the record's `long_context_tokens`.
    long_requests: i64,
    long_input: i64,
    long_cache_write: i64,
    long_cache_write_1h: i64,
    long_cache_read: i64,
    long_output: i64,
    /// The tier of the request in flight: its tokens land in the long bucket.
    cur_long: bool,
    /// The last usage-log write error, reported in `usage`.
    log_error: Option<String>,
    /// The twelve counts of each model that spent them, keyed by the response's model.
    by_model: std::collections::BTreeMap<String, Usage>,
    /// The counts of each calling chat, keyed by its id, each with its own `by_model`
    /// (so its cost can be priced per model). Kept after the chat is deleted.
    by_agent: std::collections::BTreeMap<String, Usage>,
}

/// The sidecar's keys, in the order [`Usage::counters`] lists the counts.
const FIELDS: [&str; 12] = [
    "requests",
    "input",
    "cache_write",
    "cache_write_1h",
    "cache_read",
    "output",
    "long_requests",
    "long_input",
    "long_cache_write",
    "long_cache_write_1h",
    "long_cache_read",
    "long_output",
];

impl Usage {
    /// The twelve persisted counts, the long-context buckets included.
    fn counters(&self) -> [i64; 12] {
        [
            self.requests,
            self.input,
            self.cache_write,
            self.cache_write_1h,
            self.cache_read,
            self.output,
            self.long_requests,
            self.long_input,
            self.long_cache_write,
            self.long_cache_write_1h,
            self.long_cache_read,
            self.long_output,
        ]
    }

    fn from_counters(c: [i64; 12]) -> Usage {
        Usage {
            requests: c[0],
            input: c[1],
            cache_write: c[2],
            cache_write_1h: c[3],
            cache_read: c[4],
            output: c[5],
            long_requests: c[6],
            long_input: c[7],
            long_cache_write: c[8],
            long_cache_write_1h: c[9],
            long_cache_read: c[10],
            long_output: c[11],
            ..Usage::default()
        }
    }

    /// The twelve counts alone, with no per-model map.
    fn plain(&self) -> Usage {
        Usage::from_counters(self.counters())
    }

    /// `self`'s counts plus `other`'s. The tier and the write errors come from `other`,
    /// the since-boot side that carries them.
    fn plus(&self, other: &Usage) -> Usage {
        let (a, b) = (self.counters(), other.counters());
        let sum: [i64; 12] = std::array::from_fn(|i| a[i] + b[i]);
        let mut by_model = std::collections::BTreeMap::new();
        for m in self.by_model.keys().chain(other.by_model.keys()) {
            if by_model.contains_key(m) {
                continue;
            }
            let a = self
                .by_model
                .get(m)
                .map_or_else(Usage::default, Usage::plain);
            let b = other
                .by_model
                .get(m)
                .map_or_else(Usage::default, Usage::plain);
            by_model.insert(m.clone(), a.plus(&b));
        }
        let mut by_agent = std::collections::BTreeMap::new();
        let none = Usage::default();
        for c in self.by_agent.keys().chain(other.by_agent.keys()) {
            if by_agent.contains_key(c) {
                continue;
            }
            let a = self.by_agent.get(c).unwrap_or(&none);
            let b = other.by_agent.get(c).unwrap_or(&none);
            by_agent.insert(c.clone(), a.plus(b));
        }
        Usage {
            cur_long: other.cur_long,
            log_error: other.log_error.clone(),
            by_model,
            by_agent,
            ..Usage::from_counters(sum)
        }
    }

    /// The twelve counts as JSON object entries, by [`FIELDS`].
    fn counts_json(&self) -> Map<String, Value> {
        FIELDS
            .iter()
            .zip(self.counters())
            .map(|(k, v)| ((*k).to_string(), json!(v)))
            .collect()
    }

    /// The sidecar's JSON: the twelve counts, `by_model` (each model's twelve counts) and
    /// `by_agent` (each calling chat's counts, with its own `by_model`).
    fn to_json(&self) -> Value {
        let mut out = self.counts_json();
        let models: Map<String, Value> = self
            .by_model
            .iter()
            .map(|(m, u)| (m.clone(), Value::Object(u.counts_json())))
            .collect();
        out.insert("by_model".into(), Value::Object(models));
        if !self.by_agent.is_empty() {
            let agents: Map<String, Value> = self
                .by_agent
                .iter()
                .map(|(c, u)| (c.clone(), u.to_json()))
                .collect();
            out.insert("by_agent".into(), Value::Object(agents));
        }
        Value::Object(out)
    }

    /// The counts a sidecar holds. A missing or non-integer key reads as 0; `by_model`
    /// and `by_agent` are read when present (an old sidecar has none).
    fn from_json(v: &Value) -> Usage {
        let mut u =
            Usage::from_counters(FIELDS.map(|k| v.get(k).and_then(Value::as_i64).unwrap_or(0)));
        u.by_model = v
            .get("by_model")
            .and_then(Value::as_object)
            .map(|m| {
                m.iter()
                    .map(|(k, x)| (k.clone(), Usage::from_json(x)))
                    .collect()
            })
            .unwrap_or_default();
        u.by_agent = v
            .get("by_agent")
            .and_then(Value::as_object)
            .map(|m| {
                m.iter()
                    .map(|(k, x)| (k.clone(), Usage::from_json(x)))
                    .collect()
            })
            .unwrap_or_default();
        u
    }

    /// Applies `f` to the total and to `model`'s counts, and, when the request has a
    /// `caller`, to the caller's counts and the caller's `model` counts.
    fn bump(&mut self, model: &str, caller: Option<&str>, f: impl Fn(&mut Usage)) {
        f(self);
        f(self.by_model.entry(model.to_string()).or_default());
        if let Some(c) = caller {
            let agent = self.by_agent.entry(c.to_string()).or_default();
            f(agent);
            f(agent.by_model.entry(model.to_string()).or_default());
        }
    }

    /// What these counts cost at `prices`, when BOTH base prices are set (USD per million
    /// tokens): the shared computation ([`fantastic_ai::prices::cost_of`]), an unset cache
    /// price taking Anthropic's default rate for `model`.
    fn cost_of(&self, model: &str, prices: &Prices) -> Option<Cost> {
        let base = Tally {
            input: self.input,
            write_5m: self.cache_write,
            write_1h: self.cache_write_1h,
            read: self.cache_read,
            output: self.output,
        };
        let long = Tally {
            input: self.long_input,
            write_5m: self.long_cache_write,
            write_1h: self.long_cache_write_1h,
            read: self.long_cache_read,
            output: self.long_output,
        };
        fantastic_ai::prices::cost_of(model, base, long, prices, cache_defaults())
    }

    /// The cost of the models in `by_model` at the book's prices, and the models with no
    /// entry (unpriced, never $0). The sum is `None` when the book is empty, or when every
    /// model that spent is unpriced.
    fn cost_by_model(&self, book: &PriceBook) -> (Option<Cost>, Vec<String>) {
        let (mut sum, mut priced, mut unpriced) = (Cost::default(), 0, Vec::new());
        for (m, u) in &self.by_model {
            match book.prices_for(m).and_then(|p| u.cost_of(m, &p)) {
                Some(c) => {
                    sum = sum.plus(c);
                    priced += 1;
                }
                None => unpriced.push(m.clone()),
            }
        }
        let known = !book.is_empty() && (priced > 0 || unpriced.is_empty());
        (known.then_some(sum), unpriced)
    }

    /// [`Usage::snapshot`] with the record's per-model prices: `cost_usd` (the total) and
    /// its breakdown ([`fantastic_ai::prices::Cost::breakdown`], `saved_usd` included) are
    /// the sums over `by_model`, each model carries its `cost_usd` (or `unpriced`), and
    /// `by_agent` holds each calling chat's counts and cost.
    fn snapshot_priced(&self, book: &PriceBook) -> Value {
        let mut out = self.snapshot("", &Prices::default());
        let priced = !book.is_empty();
        let (sum, unpriced) = self.cost_by_model(book);
        if let (Some(cost), Some(m)) = (sum, out.as_object_mut()) {
            cost.priced_into(m);
        }
        if !unpriced.is_empty() && priced {
            out["unpriced_models"] = json!(unpriced);
        }
        let models: Map<String, Value> = self
            .by_model
            .iter()
            .map(|(m, u)| {
                let mut v = u.model_snapshot();
                if priced {
                    match book.prices_for(m).and_then(|p| u.cost_of(m, &p)) {
                        Some(c) => {
                            if let Some(m) = v.as_object_mut() {
                                c.priced_into(m);
                            }
                        }
                        None => v["unpriced"] = json!(true),
                    }
                }
                (m.clone(), v)
            })
            .collect();
        out["by_model"] = Value::Object(models);
        let agents: Map<String, Value> = self
            .by_agent
            .iter()
            .map(|(c, u)| (c.clone(), u.agent_snapshot(book)))
            .collect();
        out["by_agent"] = Value::Object(agents);
        out
    }

    /// One calling chat's counts for `by_agent`: requests, input, cache write and read,
    /// output, and `cost_usd` with its breakdown when a model it used is priced
    /// (`unpriced_models` names the ones that are not).
    fn agent_snapshot(&self, book: &PriceBook) -> Value {
        let mut v = json!({
            "requests": self.requests + self.long_requests,
            "input": self.input + self.long_input,
            "cache_write": self.cache_write + self.cache_write_1h + self.long_cache_write + self.long_cache_write_1h,
            "cache_read": self.cache_read + self.long_cache_read,
            "output": self.output + self.long_output,
        });
        let (sum, unpriced) = self.cost_by_model(book);
        if let (Some(cost), Some(m)) = (sum, v.as_object_mut()) {
            cost.priced_into(m);
        }
        if !unpriced.is_empty() && !book.is_empty() {
            v["unpriced_models"] = json!(unpriced);
        }
        v
    }

    /// What the counts derive to, with the record's prices when BOTH base prices are set
    /// (USD per million tokens). `model` picks the default cache rates.
    fn snapshot(&self, model: &str, prices: &Prices) -> Value {
        let input = self.input + self.long_input;
        let cache_write_5m = self.cache_write + self.long_cache_write;
        let cache_write_1h = self.cache_write_1h + self.long_cache_write_1h;
        let cache_write = cache_write_5m + cache_write_1h;
        let cache_read = self.cache_read + self.long_cache_read;
        let output = self.output + self.long_output;
        let prompt = input + cache_write + cache_read;
        let saved = saved_tokens(cache_read, cache_write);
        let hit_rate = if prompt > 0 {
            json!(cache_read as f64 / prompt as f64)
        } else {
            json!(0)
        };
        let mut out = Map::new();
        out.insert("requests".into(), json!(self.requests + self.long_requests));
        let [k_input, k_cache_write, k_cache_read, k_output] = USAGE_KEYS;
        out.insert(k_input.into(), json!(input));
        out.insert(k_cache_write.into(), json!(cache_write));
        out.insert(k_cache_read.into(), json!(cache_read));
        out.insert(k_output.into(), json!(output));
        out.insert("prompt_tokens".into(), json!(prompt));
        out.insert("hit_rate".into(), hit_rate);
        out.insert("saved_tokens".into(), json!(saved));
        out.insert("long_context_requests".into(), json!(self.long_requests));
        if let Some(e) = self.log_error.as_ref() {
            out.insert("usage_log_error".into(), json!(e));
        }
        if let Some(cost) = self.cost_of(model, prices) {
            cost.priced_into(&mut out);
        }
        let models: Map<String, Value> = self
            .by_model
            .iter()
            .map(|(m, u)| (m.clone(), u.model_snapshot()))
            .collect();
        out.insert("by_model".into(), Value::Object(models));
        Value::Object(out)
    }

    /// One model's counts for `by_model`: requests, input, cache write and read, output,
    /// hit_rate and saved_tokens. The prices are added by [`Usage::snapshot_priced`].
    fn model_snapshot(&self) -> Value {
        let input = self.input + self.long_input;
        let cache_write = self.cache_write
            + self.cache_write_1h
            + self.long_cache_write
            + self.long_cache_write_1h;
        let cache_read = self.cache_read + self.long_cache_read;
        let prompt = input + cache_write + cache_read;
        let hit_rate = if prompt > 0 {
            json!(cache_read as f64 / prompt as f64)
        } else {
            json!(0)
        };
        json!({
            "requests": self.requests + self.long_requests,
            "input": input,
            "cache_write": cache_write,
            "cache_read": cache_read,
            "output": self.output + self.long_output,
            "hit_rate": hit_rate,
            "saved_tokens": saved_tokens(cache_read, cache_write),
        })
    }
}

/// This bundle's default cache rates ([`fantastic_ai::prices::cache_defaults_of`]): an
/// entry's unset cache price bills at them.
fn cache_defaults() -> Option<fantastic_ai::prices::CacheDefaults> {
    fantastic_ai::prices::cache_defaults_of(NAME)
}

/// The agent's running counts — created on first use.
fn usage_of(kernel: &Kernel, agent_id: &AgentId) -> Arc<Mutex<Usage>> {
    let shared = shared(kernel);
    let mut table = shared.usage.lock().expect("usage table poisoned");
    Arc::clone(
        table
            .entry(agent_id.as_str().to_string())
            .or_insert_with(|| Arc::new(Mutex::new(Usage::default()))),
    )
}

/// The agent's base counts, read from its sidecar the first time this process asks
/// ([`preload_base`] asks first, off the threads the agents share).
fn base_of(agent_id: &AgentId, kernel: &Kernel) -> Arc<Mutex<Usage>> {
    let shared = shared(kernel);
    let known = shared
        .base
        .lock()
        .expect("usage base poisoned")
        .get(agent_id.as_str())
        .cloned();
    if let Some(base) = known {
        return base;
    }
    // a file that cannot be read is the file's own error: the base is then this process's
    let loaded = Sidecar::of(agent_id, kernel)
        .and_then(|f| f.read())
        .map_or_else(Usage::default, |v| Usage::from_json(&v));
    let mut table = shared.base.lock().expect("usage base poisoned");
    let base = table.entry(agent_id.as_str().to_string());
    Arc::clone(base.or_insert_with(|| Arc::new(Mutex::new(loaded))))
}

/// Before the agent's counts are first read: with no sidecar, the base is what its
/// params store kept — a read, A STEP (#795): `next` runs once it is in (`base_of` reads
/// no store).
async fn preload_base<R, F, Fut>(agent_id: &AgentId, kernel: &Arc<Kernel>, rec: R, next: F)
where
    R: Send + 'static,
    F: FnOnce(R) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let known = shared(kernel)
        .base
        .lock()
        .expect("usage base poisoned")
        .contains_key(agent_id.as_str());
    let (me, k) = (agent_id.clone(), Arc::clone(kernel));
    let known = known
        || fantastic_fs::off(move || {
            let file = Sidecar::of(&me, &k).is_some_and(|f| f.path().is_file());
            if file {
                base_of(&me, &k);
            }
            file
        })
        .await;
    if known {
        return next(rec).await;
    }
    let id = agent_id.as_str().to_string();
    let k = Arc::clone(kernel);
    fantastic_ai::remote_provider::kept_usage(agent_id, kernel, rec, move |rec, kept| async move {
        if let Some(kept) = kept {
            shared(&k)
                .base
                .lock()
                .expect("usage base poisoned")
                .entry(id)
                .or_insert_with(|| Arc::new(Mutex::new(Usage::from_json(&kept))));
        }
        next(rec).await;
    })
    .await;
}

/// Forget an agent's counts on this kernel: the since-boot ones and the base.
fn forget_counts(kernel: &Kernel, agent_id: &str) {
    let shared = shared(kernel);
    shared
        .usage
        .lock()
        .expect("usage table poisoned")
        .remove(agent_id);
    shared
        .base
        .lock()
        .expect("usage base poisoned")
        .remove(agent_id);
}

/// The record's sampling knobs beside `temperature` that the Messages API takes, each with
/// its name there; it has none for the others.
const SAMPLING: [(&str, &str); 3] = [
    ("top_p", "top_p"),
    ("top_k", "top_k"),
    ("stop", "stop_sequences"),
];

/// The Messages provider. PURE RAW TEXT.
struct AnthropicProvider {
    endpoint: String,
    model: String,
    key: Arc<dyn KeySource>,
    max_tokens: i64,
    temperature: Option<f64>,
    /// The record's other sampling knobs the API takes, under its names ([`SAMPLING`]).
    sampling: Map<String, Value>,
    /// The pass's effort (#965); `None` sends none.
    effort: Option<Effort>,
    thinking_display: Option<String>,
    /// The since-boot counts this process adds to.
    usage: Arc<Mutex<Usage>>,
    /// The counts from before this process, which the sidecar keeps.
    base: Arc<Mutex<Usage>>,
    /// The agent's sidecar file, where the running total is written.
    usage_file: Option<Arc<Sidecar>>,
    /// The kernel the params store is reached through.
    kernel: Arc<Kernel>,
    report: ReportCell,
    /// The read clock: the longest the API may go without a byte, headers
    /// included ([`within`]).
    stream_idle: Duration,
    /// Prompt tokens above which a request is billed at the long-context prices.
    long_context_tokens: Option<i64>,
    /// The path each request appends one JSON usage line to, on the file bridge.
    usage_log: Option<String>,
    /// The file_bridge the usage log is appended through.
    file_bridge_id: Option<String>,
    /// The agent id, written into each usage line.
    agent_id: String,
    /// The chat that sent this `complete` (the `rid`'s prefix); its counts go to `by_agent`.
    caller: Option<String>,
}

impl AnthropicProvider {
    /// The request body.
    fn body(&self, messages: &[Value], max_tokens: Option<i64>) -> Value {
        // the agent's marks, exactly: none of the backend's own
        let (system, system_marked, messages) = to_wire(messages, true);
        let call_max = max_tokens.unwrap_or(self.max_tokens);
        let mut body = Map::new();
        body.insert("model".into(), json!(self.model));
        body.insert("max_tokens".into(), json!(call_max));
        body.insert("messages".into(), Value::Array(messages));
        body.insert("stream".into(), json!(true));
        if !system.is_empty() {
            let system = if system_marked {
                json!([{"type": "text", "text": system, "cache_control": cache_control()}])
            } else {
                json!(system)
            };
            body.insert("system".into(), system);
        }
        if let Some(t) = self.temperature {
            body.insert("temperature".into(), json!(t));
        }
        body.extend(self.sampling.clone());
        // THE EFFORT (#965): ours maps one to one onto the API's levels
        if let Some(e) = self.effort {
            body.insert("output_config".into(), json!({"effort": e.name()}));
        }
        // ITS THINKING MODE: adaptive, shown as the provider's `thinking_display` says
        if let Some(d) = &self.thinking_display {
            body.insert("thinking".into(), json!({"type": "adaptive", "display": d}));
        }
        Value::Object(body)
    }
}

#[async_trait]
impl Provider for AnthropicProvider {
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
        r.cache_read = None;
        r.cache_write = None;
    }

    fn clear_stop_reason(&self) {
        self.report.lock().expect("report poisoned").stop_reason = None;
    }

    async fn chat(
        &self,
        messages: &[Value],
        max_tokens: Option<i64>,
    ) -> Result<ProviderStream, ProviderError> {
        let body = self.body(messages, max_tokens);
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs_f64(CONNECT_TIMEOUT))
            .build()
            .map_err(|e| {
                ProviderError::raised(
                    REFUSALS.render("http_client", &[("name", NAME), ("e", &e.to_string())]),
                )
            })?;
        let key = self
            .key
            .key(&self.endpoint)
            .await?
            .filter(|k| !k.is_empty());
        let mut req = client
            .post(&self.endpoint)
            .header("anthropic-version", ANTHROPIC_VERSION)
            .json(&body);
        if let Some(key) = &key {
            req = req.header("x-api-key", key);
        }
        // The headers are part of the read clock too: a connection that is up but
        // never answers is the same stall as a body that stops (#177).
        let sent = within(self.stream_idle, req.send())
            .await
            .map_err(|s| s.error(NAME, &self.endpoint))?;
        let resp = sent.map_err(|e| {
            ProviderError::transport(if e.is_timeout() {
                REFUSALS.render(
                    "no_answer",
                    &[
                        ("name", NAME),
                        ("endpoint", &self.endpoint),
                        ("seconds", &CONNECT_TIMEOUT.to_string()),
                    ],
                )
            } else {
                REFUSALS.render(
                    "could_not_connect",
                    &[("name", NAME), ("endpoint", &self.endpoint)],
                )
            })
        })?;
        let status = resp.status().as_u16();
        if status >= 400 {
            let stated = resp
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string);
            let detail: String = resp
                .text()
                .await
                .unwrap_or_default()
                .chars()
                .take(500)
                .collect();
            let why = if matches!(status, 401 | 403) {
                REFUSALS.text("wants_key")
            } else {
                ""
            };
            // the shared classifier: a 5xx (529 included) is the link, a 401 or 404 no
            // retry mends
            return Err(ProviderError::raised(REFUSALS.render(
                "answered_http",
                &[
                    ("name", NAME),
                    ("endpoint", &self.endpoint),
                    ("status", &status.to_string()),
                    ("why", why),
                    ("detail", &detail),
                ],
            ))
            .for_status(status)
            .stated_wait(stated.as_deref()));
        }
        Ok(consume_sse(
            resp,
            Arc::clone(&self.report),
            Arc::clone(&self.usage),
            self.endpoint.clone(),
            max_tokens.is_none().then_some(self.max_tokens),
            self.stream_idle,
            StreamLog {
                long_context_tokens: self.long_context_tokens,
                path: self.usage_log.clone(),
                file_bridge_id: self.file_bridge_id.clone(),
                agent_id: self.agent_id.clone(),
                model: self.model.clone(),
                caller: self.caller.clone(),
                base: Arc::clone(&self.base),
                persist_to: self.usage_file.clone(),
                kernel: Arc::clone(&self.kernel),
            },
        ))
    }
}

/// The SSE body as a LIVE stream of tokens, per line.
fn consume_sse(
    resp: reqwest::Response,
    report: ReportCell,
    usage: Arc<Mutex<Usage>>,
    endpoint: String,
    main_pass_max: Option<i64>,
    stream_idle: Duration,
    log: StreamLog,
) -> ProviderStream {
    let inner = resp.bytes_stream();
    let init = (
        inner,
        SseState {
            buf: Vec::new(),
            wrap: ThinkWrap::new(fantastic_ai::grammar::Grammar::shipped()),
            thought_block: None,
            report,
            usage,
            billed_out: 0,
            stopped: false,
            stored: false,
            ended: false,
            line_due: false,
            endpoint,
            main_pass_max,
            cur_model: log.model.clone(),
            log,
            cur: RequestCounts::default(),
        },
        VecDeque::new(),
        false,
    );
    Box::pin(futures_util::stream::unfold(
        init,
        move |(mut inner, mut st, mut pending, mut finished)| async move {
            loop {
                if !st.ended && (st.stopped || finished) {
                    st.ended = true;
                    st.file_settled().await;
                }
                if st.store_due(finished) {
                    st.stored = true;
                    st.store_total().await;
                }
                if st.line_due && (st.stopped || finished) {
                    st.line_due = false;
                    st.usage_line().await;
                }
                if let Some(ev) = pending.pop_front() {
                    return Some((ev, (inner, st, pending, finished)));
                }
                if finished {
                    return None;
                }
                // THE READ CLOCK: a body that goes quiet for the idle window is a
                // stalled stream — the connection is dropped with this stream and
                // the pass fails with the error row, instead of holding the lock
                // until the send ceiling (#177).
                let chunk = match within(stream_idle, inner.next()).await {
                    Ok(chunk) => chunk,
                    Err(stalled) => {
                        finished = true;
                        pending.push_back(Err(stalled.error(NAME, &st.endpoint)));
                        continue;
                    }
                };
                let Some(chunk_res) = chunk else {
                    finished = true;
                    st.end(&mut pending);
                    continue;
                };
                match chunk_res {
                    Ok(bytes) => st.buf.extend_from_slice(&bytes),
                    Err(_) => {
                        finished = true;
                        pending.push_back(Err(ProviderError::transport(REFUSALS.render(
                            "dropped_stream",
                            &[("name", NAME), ("endpoint", &st.endpoint)],
                        ))));
                        continue;
                    }
                }
                while let Some(nl) = st.buf.iter().position(|b| *b == b'\n') {
                    let line_bytes: Vec<u8> = st.buf.drain(..=nl).collect();
                    let line = String::from_utf8_lossy(&line_bytes[..line_bytes.len() - 1])
                        .trim_end_matches('\r')
                        .to_string();
                    if let Err(e) = st.decode_line(&line, &mut pending) {
                        finished = true;
                        pending.push_back(Err(e));
                        break;
                    }
                }
            }
        },
    ))
}

/// Where a request's usage line goes: the threshold, the file, the agent and model.
struct StreamLog {
    long_context_tokens: Option<i64>,
    /// The usage log's path on the file bridge.
    path: Option<String>,
    /// The file_bridge the usage log is appended through.
    file_bridge_id: Option<String>,
    agent_id: String,
    model: String,
    /// The chat that sent the `complete`, when it names itself in the `rid`.
    caller: Option<String>,
    /// The counts from before this process: the sidecar's total is this plus the
    /// since-boot counts.
    base: Arc<Mutex<Usage>>,
    /// The sidecar the running total is written to, when the agent has a dir.
    persist_to: Option<Arc<Sidecar>>,
    /// The kernel the agent's params store is reached through: a running total the
    /// sidecar does not hold is written there, once a request ends.
    kernel: Arc<Kernel>,
}

/// Counts one request's prompt into `u`: the base bucket, or the long-context one.
fn add_prompt(u: &mut Usage, long: bool, input: i64, write: i64, write_1h: i64, read: i64) {
    if long {
        u.long_requests += 1;
        u.long_input += input;
        u.long_cache_write += write - write_1h;
        u.long_cache_write_1h += write_1h;
        u.long_cache_read += read;
    } else {
        u.requests += 1;
        u.input += input;
        u.cache_write += write - write_1h;
        u.cache_write_1h += write_1h;
        u.cache_read += read;
    }
}

/// One request's own counts, as the stream sees them (the usage log's line).
#[derive(Default)]
struct RequestCounts {
    input: i64,
    cache_write: i64,
    cache_read: i64,
    output: i64,
    long: bool,
}

struct SseState {
    buf: Vec<u8>,
    wrap: ThinkWrap,
    /// The index of the open thinking content block, whose stop closes the span.
    thought_block: Option<i64>,
    report: ReportCell,
    usage: Arc<Mutex<Usage>>,
    /// The output tokens this stream has already billed to the agent's usage.
    billed_out: i64,
    stopped: bool,
    /// The running total with this request's counts is kept: in the sidecar, or in the
    /// params store.
    stored: bool,
    /// The request is over and its usage file was asked whether it holds the total.
    ended: bool,
    /// This request is billed and its usage line is not yet appended to the log: it goes
    /// when the stream ends, or is dropped.
    line_due: bool,
    endpoint: String,
    /// `Some(bound)` on a MAIN pass, where a cut is a failure.
    main_pass_max: Option<i64>,
    log: StreamLog,
    cur: RequestCounts,
    /// The model the open request's response names (`message_start`), or the log's.
    cur_model: String,
}

impl SseState {
    fn decode_line(
        &mut self,
        line: &str,
        out: &mut VecDeque<Result<ProviderEvent, ProviderError>>,
    ) -> Result<(), ProviderError> {
        let Some(rest) = line.strip_prefix("data:") else {
            return Ok(());
        };
        let data = rest.trim();
        if data.is_empty() {
            return Ok(());
        }
        let evt: Value = serde_json::from_str(data).map_err(|e| ProviderError {
            message: e.to_string(),
            kind: "JSONDecodeError",
            class: fantastic_ai::provider::ErrorClass::Pass,
            retry_after: None,
            text: None,
        })?;
        match evt.get("type").and_then(Value::as_str).unwrap_or("") {
            "message_start" => {
                // the model the response names; the log's when it names none
                let model = evt["message"]["model"].as_str().filter(|m| !m.is_empty());
                self.cur_model = model.map_or_else(|| self.log.model.clone(), str::to_string);
                let u = &evt["message"]["usage"];
                let count = |k: &str| u.get(k).and_then(Value::as_i64).unwrap_or(0);
                let (input, write, read) = (
                    count("input_tokens"),
                    count("cache_creation_input_tokens"),
                    count("cache_read_input_tokens"),
                );
                // the 1-hour part of the write, priced apart; the rest is the 5-minute write
                let write_1h = u["cache_creation"]["ephemeral_1h_input_tokens"]
                    .as_i64()
                    .unwrap_or(0)
                    .clamp(0, write.max(0));
                let total = input + write + read;
                {
                    let mut report = self.report.lock().expect("report poisoned");
                    report.prompt_tokens = (total > 0).then_some(total);
                    // the cache counts, only when the endpoint named them
                    let named = |k: &str| u.get(k).and_then(Value::as_i64);
                    report.cache_read = named("cache_read_input_tokens");
                    report.cache_write = named("cache_creation_input_tokens");
                }
                let long = self.log.long_context_tokens.is_some_and(|t| total > t);
                self.cur = RequestCounts {
                    input,
                    cache_write: write,
                    cache_read: read,
                    output: 0,
                    long,
                };
                let mut usage = self.usage.lock().expect("usage poisoned");
                usage.cur_long = long;
                let caller = self.log.caller.as_deref();
                usage.bump(&self.cur_model, caller, |u| {
                    add_prompt(u, long, input, write, write_1h, read);
                });
                drop(usage);
                self.line_due = true;
                self.persist();
            }
            // A THINKING BLOCK IS THINKING (#973), its text shown or not: the span opens
            // at its start and closes at its stop
            "content_block_start" => {
                let kind = evt["content_block"]["type"].as_str().unwrap_or("");
                if matches!(kind, "thinking" | "redacted_thinking") {
                    self.thought_block = evt["index"].as_i64();
                    if let Some(m) = self.wrap.open_marker() {
                        out.push_back(Ok(ProviderEvent::Token(m.to_string())));
                    }
                }
            }
            "content_block_stop" => {
                if self.thought_block.is_some() && self.thought_block == evt["index"].as_i64() {
                    self.thought_block = None;
                    if let Some(m) = self.wrap.close_marker() {
                        out.push_back(Ok(ProviderEvent::Token(m.to_string())));
                    }
                }
            }
            "content_block_delta" => {
                let delta = &evt["delta"];
                match delta.get("type").and_then(Value::as_str) {
                    Some("thinking_delta") => {
                        let t = delta.get("thinking").and_then(Value::as_str).unwrap_or("");
                        if !t.is_empty() {
                            if let Some(m) = self.wrap.open_marker() {
                                out.push_back(Ok(ProviderEvent::Token(m.to_string())));
                            }
                            out.push_back(Ok(ProviderEvent::Token(t.to_string())));
                        }
                    }
                    Some("text_delta") => {
                        let t = delta.get("text").and_then(Value::as_str).unwrap_or("");
                        if !t.is_empty() {
                            if let Some(m) = self.wrap.close_marker() {
                                out.push_back(Ok(ProviderEvent::Token(m.to_string())));
                            }
                            out.push_back(Ok(ProviderEvent::Token(t.to_string())));
                        }
                    }
                    _ => {}
                }
            }
            "message_delta" => {
                if let Some(r) = evt["delta"].get("stop_reason").and_then(Value::as_str) {
                    self.report.lock().expect("report poisoned").stop_reason = Some(r.to_string());
                }
                if let Some(n) = evt["usage"]
                    .get("output_tokens")
                    .and_then(Value::as_i64)
                    .filter(|n| *n > 0)
                {
                    self.report
                        .lock()
                        .expect("report poisoned")
                        .completion_tokens = Some(n);
                    // message_delta carries the running total: bill the step.
                    let step = n - self.billed_out;
                    {
                        let mut usage = self.usage.lock().expect("usage poisoned");
                        let long = self.cur.long;
                        usage.bump(&self.cur_model, self.log.caller.as_deref(), |u| {
                            if long {
                                u.long_output += step;
                            } else {
                                u.output += step;
                            }
                        });
                    }
                    self.cur.output += step;
                    self.billed_out = n;
                    self.persist();
                }
            }
            "message_stop" => {
                self.stopped = true;
            }
            "error" => {
                let err = &evt["error"];
                // classed by error.type: a server fault is retried, a refusal is not (#945)
                let kind = err.get("type").and_then(Value::as_str).unwrap_or("");
                return Err(ProviderError::in_stream(
                    REFUSALS.render(
                        "stream_error",
                        &[
                            ("name", NAME),
                            ("endpoint", &self.endpoint),
                            (
                                "type",
                                &fantastic_ai::helpers::shown(
                                    err.get("type").unwrap_or(&Value::Null),
                                ),
                            ),
                            (
                                "message",
                                &fantastic_ai::helpers::shown(
                                    err.get("message").unwrap_or(&Value::Null),
                                ),
                            ),
                        ],
                    ),
                    kind,
                ));
            }
            _ => {}
        }
        Ok(())
    }

    /// The running total (the base plus this process's counts) is due in the agent's
    /// usage file ([`fantastic_ai::usage_file`]): its one writer takes it, and the stream
    /// goes on. Every count change marks it, so a stream that dies mid-answer keeps what
    /// it had billed. A write error does not fail the pass: the file keeps it, `usage`
    /// reports it, and the total then goes to the params store at the request's end.
    fn persist(&mut self) {
        let Some(file) = &self.log.persist_to else {
            return;
        };
        let (base, usage) = (Arc::clone(&self.log.base), Arc::clone(&self.usage));
        file.changed(move || {
            let base = base.lock().expect("usage base poisoned");
            let total = base.plus(&usage.lock().expect("usage poisoned"));
            total.to_json()
        });
        self.stored = file.error().is_none();
    }

    /// THE REQUEST IS OVER: a provider with a params store learns from its file's writer
    /// whether the file holds the total (the one write in flight, no new one), so a total
    /// the file cannot take is kept in the store by this same request. A provider with no
    /// store has nowhere else to keep it and waits for nothing.
    async fn file_settled(&mut self) {
        let Some(file) = &self.log.persist_to else {
            return;
        };
        let id = AgentId::from(self.log.agent_id.as_str());
        let has_store = helpers::agent_meta(&id, &self.log.kernel)
            .get("memory_store_id")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty());
        if has_store {
            file.written().await;
            self.stored = file.error().is_none();
        }
    }

    /// The base plus this process's counts.
    fn total(&self) -> Usage {
        let base = self.log.base.lock().expect("usage base poisoned");
        let boot = self.usage.lock().expect("usage poisoned");
        base.plus(&boot)
    }

    /// The request is over (stopped, or the stream ended) with counts billed, and nothing
    /// holds them yet: every write to the params store is a row more, so a total the sidecar
    /// holds is not written there too.
    fn store_due(&self, finished: bool) -> bool {
        !self.stored && (self.stopped || finished) && (self.cur.input > 0 || self.billed_out > 0)
    }

    /// Write the running total to the agent's params store (a provider with none keeps
    /// none) — a write, A STEP (#795): the stream goes on, and a write error, when its
    /// settle says so, is kept in `Usage` and reported; it does not fail the pass. It
    /// runs in the provider's own task, so the write is the provider's.
    async fn store_total(&self) {
        let id = AgentId::from(self.log.agent_id.as_str());
        let total = self.total().to_json();
        let usage = Arc::clone(&self.usage);
        fantastic_ai::remote_provider::keep_usage(
            &id,
            &self.log.kernel,
            &total,
            usage,
            |usage, r| async move {
                if let Err(e) = r {
                    usage.lock().expect("usage poisoned").log_error = Some(e);
                }
            },
        )
        .await;
    }

    /// Append this request's own counts as one JSON line to the usage log: a file_bridge
    /// `append`, a call whose settle is not waited for (#935). A refusal, or a record
    /// with no `file_bridge_id`, does not fail the pass: it is kept in `Usage` and reported.
    fn usage_line(&self) -> futures_util::future::BoxFuture<'static, ()> {
        let nothing = Box::pin(std::future::ready(()));
        let Some(path) = &self.log.path else {
            return nothing;
        };
        let Some(bridge) = &self.log.file_bridge_id else {
            self.usage.lock().expect("usage poisoned").log_error =
                Some(REFUSALS.render("usage_log_no_bridge", &[("path", path)]));
            return nothing;
        };
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0);
        let line = json!({
            "ts": ts,
            "agent": self.log.agent_id,
            "model": self.log.model,
            (USAGE_KEYS[0]): self.cur.input,
            (USAGE_KEYS[1]): self.cur.cache_write,
            (USAGE_KEYS[2]): self.cur.cache_read,
            (USAGE_KEYS[3]): self.cur.output,
            "long_context": self.cur.long,
        });
        let item = Item::new(
            AgentId::from(bridge.as_str()),
            json!({"type": "append", "path": path, "bytes": format!("{line}\n")}),
        );
        let (usage, path) = (Arc::clone(&self.usage), path.clone());
        let kernel = Arc::clone(&self.log.kernel);
        Box::pin(async move {
            kernel
                .call_then(item, move |out| async move {
                    if out.status != Status::Completed
                        || out.result.get("error").is_some_and(|e| !e.is_null())
                    {
                        let why = fantastic_kernel::refusal::error_text(&out.result)
                            .unwrap_or_else(|| out.status.as_str().to_string());
                        usage.lock().expect("usage poisoned").log_error =
                            Some(format!("{path}: {why}"));
                    }
                })
                .await;
        })
    }

    fn end(&mut self, out: &mut VecDeque<Result<ProviderEvent, ProviderError>>) {
        if let Some(m) = self.wrap.close_marker() {
            out.push_back(Ok(ProviderEvent::Token(m.to_string())));
        }
        if !self.stopped {
            out.push_back(Err(ProviderError::transport(REFUSALS.render(
                "no_message_stop",
                &[("name", NAME), ("endpoint", &self.endpoint)],
            ))));
            return;
        }
        let cut = self
            .report
            .lock()
            .expect("report poisoned")
            .stop_reason
            .as_deref()
            == Some("max_tokens");
        if let (true, Some(bound)) = (cut, self.main_pass_max) {
            // the error takes the text streamed before it with it: the chat runs its
            // finished calls, or keeps it above the error
            out.push_back(Err(ProviderError::raised(REFUSALS.render(
                "cut_at_max_tokens",
                &[("name", NAME), ("bound", &bound.to_string())],
            ))
            .cut()));
        }
    }
}

impl Drop for SseState {
    /// A REQUEST CUT IN MID-STREAM (a stop, a limit, a runaway answer) was billed: its usage
    /// line is appended too, by a task of the provider's own, as nothing reads this stream on.
    fn drop(&mut self) {
        if self.line_due && tokio::runtime::Handle::try_current().is_ok() {
            fantastic_kernel::spawn_inherit(self.usage_line());
        }
    }
}

// ─── the record ─────────────────────────────────────────────────────────────

/// A positive integer field of the record, as its declaration types it (`range(min = 1)`).
fn int_of(v: Option<&Value>) -> Option<i64> {
    v.and_then(Value::as_i64)
}

/// The pass's output budget: the calling chat's `max_tokens`, else the one read from the API.
fn pass_max_tokens(meta: &Map<String, Value>) -> Result<i64, ProviderError> {
    int_of(meta.get("max_tokens")).ok_or_else(|| {
        ProviderError::value_error(REFUSALS.render("chat_no_max_tokens", &[("name", NAME)]))
    })
}

/// The provider for a record (`complete` lays the pass's `model` over the agent's),
/// for the `caller` chat whose spend `by_agent` keeps.
fn build_provider_with(
    agent_id: &AgentId,
    kernel: &Arc<Kernel>,
    meta: Map<String, Value>,
    key: Arc<dyn KeySource>,
    caller: Option<String>,
) -> Arc<dyn Provider> {
    let built = (|| -> Result<AnthropicProvider, ProviderError> {
        Ok(AnthropicProvider {
            endpoint: helpers::required_meta(&meta, "endpoint", NAME)?
                .trim_end_matches('/')
                .to_string(),
            model: helpers::required_meta(&meta, "model", NAME)?,
            key,
            max_tokens: pass_max_tokens(&meta)?,
            temperature: meta.get("temperature").and_then(Value::as_f64),
            sampling: SAMPLING
                .iter()
                .filter_map(|(k, name)| {
                    let v = meta.get(*k).filter(|v| !v.is_null())?;
                    Some(((*name).to_string(), v.clone()))
                })
                .collect(),
            effort: effort_of(&meta),
            thinking_display: meta
                .get("thinking_display")
                .and_then(Value::as_str)
                .map(String::from),
            usage: usage_of(kernel, agent_id),
            base: base_of(agent_id, kernel),
            usage_file: Sidecar::of(agent_id, kernel),
            kernel: Arc::clone(kernel),
            report: ReportCell::default(),
            stream_idle: stream_idle_of(&meta),
            long_context_tokens: int_of(meta.get("long_context_tokens")),
            usage_log: meta
                .get("usage_log")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(String::from),
            file_bridge_id: meta
                .get("file_bridge_id")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(String::from),
            agent_id: agent_id.as_str().to_string(),
            caller,
        })
    })();
    match built {
        Ok(p) => Arc::new(p),
        Err(e) => Arc::new(Unconfigured(e)),
    }
}

/// A count's snapshot with the record's prices applied.
fn priced(counts: &Usage, meta: &Map<String, Value>) -> Value {
    counts.snapshot_priced(&PriceBook::of(meta))
}

/// The agent's counts since it was created: the sidecar's base plus this process's.
fn total_counts(agent_id: &AgentId, kernel: &Kernel) -> Usage {
    let base_arc = base_of(agent_id, kernel);
    let base = base_arc.lock().expect("usage base poisoned");
    let boot_arc = usage_of(kernel, agent_id);
    let boot = boot_arc.lock().expect("usage poisoned");
    base.plus(&boot)
}

/// The agent's counts since it was created, with the record's prices applied, and why
/// its usage file does not hold them when it does not (unreadable, or a failed write).
fn usage_now(agent_id: &AgentId, kernel: &Kernel) -> Value {
    let meta = helpers::agent_meta(agent_id, kernel);
    let mut out = priced(&total_counts(agent_id, kernel), &meta);
    let error = Sidecar::of(agent_id, kernel).and_then(|f| f.error());
    if let (Some(m), Some(e)) = (out.as_object_mut(), error) {
        m.entry("usage_log_error").or_insert_with(|| json!(e));
    }
    out
}

/// `usage` with `reset`: the counts go to zero, the ones the usage file holds too; a
/// provider with no file zeroes what its params store keeps — a write, A STEP (#795):
/// `next` runs once it settled, and a refusal is kept in `Usage` and reported.
async fn reset_counts<R, F, Fut>(agent_id: &AgentId, kernel: &Arc<Kernel>, rec: R, next: F)
where
    R: Send + 'static,
    F: FnOnce(R) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let (base, boot) = (base_of(agent_id, kernel), usage_of(kernel, agent_id));
    {
        let mut base = base.lock().expect("usage base poisoned");
        *base = Usage::default();
        *boot.lock().expect("usage poisoned") = Usage::default();
    }
    let zero = Usage::default().to_json();
    if let Some(file) = Sidecar::of(agent_id, kernel) {
        fantastic_fs::off(move || file.flush(&zero)).await;
        return next(rec).await;
    }
    fantastic_ai::remote_provider::keep_usage(
        agent_id,
        kernel,
        &zero,
        (rec, boot),
        |(rec, boot), r| async move {
            if let Err(e) = r {
                boot.lock().expect("usage poisoned").log_error = Some(e);
            }
            next(rec).await;
        },
    )
    .await;
}

/// The counts this kernel process has seen since it booted (`usage_since_boot`).
fn usage_since_boot_now(agent_id: &AgentId, kernel: &Kernel) -> Value {
    let meta = helpers::agent_meta(agent_id, kernel);
    let boot_arc = usage_of(kernel, agent_id);
    let boot = boot_arc.lock().expect("usage poisoned");
    priced(&boot, &meta)
}

/// `usage` — the agent's token usage since it was created, and `usage_since_boot`
/// over this process.
fn usage_reply(agent_id: &AgentId, kernel: &Kernel) -> Value {
    let mut out = usage_now(agent_id, kernel);
    if let Some(m) = out.as_object_mut() {
        m.insert(
            "usage_since_boot".into(),
            usage_since_boot_now(agent_id, kernel),
        );
    }
    out
}

/// `reflect` — the shared base body, then what the next request will send, and the
/// usage so far.
fn reflect_reply(agent_id: &AgentId, kernel: &Kernel, capabilities: Value) -> Value {
    let mut out = verbs::reflect_base(agent_id, kernel, MAN, CFG.model_window);
    let meta = helpers::agent_meta(agent_id, kernel);
    out.insert(
        "caching".into(),
        meta.get("caching")
            .cloned()
            .unwrap_or_else(|| json!(caching::DEFAULT_MODE)),
    );
    out.insert("capabilities".into(), capabilities);
    out.insert("usage".into(), usage_now(agent_id, kernel));
    out.insert(
        "usage_since_boot".into(),
        usage_since_boot_now(agent_id, kernel),
    );
    Value::Object(out)
}

/// What the API takes of images, for a Claude model that sees them: up to 100 images
/// a request, 5 MB each, and about 1.15 megapixels each (a larger image is scaled
/// down by the API anyway, so the chat sends it at this size).
const IMAGE_LIMITS: (i64, i64, i64) = (100, 5_000_000, 1_150_000);

/// The Claude model ids known to see images (the 3 family on); a dated form of one
/// ([`fantastic_ai::prices::dated_form`]) is that model. Any other id, a `claude-2*`,
/// `claude-instant*`, a future or custom id, has no static entry; the `capabilities`
/// setting can add one.
const IMAGE_MODELS: &[&str] = &[
    "claude-3-haiku-20240307",
    "claude-3-opus-20240229",
    "claude-3-sonnet-20240229",
    "claude-3-5-haiku-20241022",
    "claude-3-5-sonnet",
    "claude-3-7-sonnet-20250219",
    "claude-sonnet-4-20250514",
    "claude-opus-4-20250514",
    "claude-opus-4-1",
    "claude-sonnet-4-5",
    "claude-haiku-4-5",
    "claude-opus-4-5",
    "claude-opus-4-6",
    "claude-opus-4-7",
    "claude-opus-5-5",
    "claude-sonnet-5-5",
    "claude-haiku-5-5",
    "claude-fable-5-1",
];

/// The static capability entry of one model id: a model of [`IMAGE_MODELS`] sees images;
/// every other id (unknown, `claude-2*`, `claude-instant*`, not a Claude one) does not.
fn static_capability(model: &str) -> Value {
    if !IMAGE_MODELS
        .iter()
        .any(|id| fantastic_ai::prices::dated_form(model, id))
    {
        return json!({"images": false});
    }
    let (max_images, max_bytes, max_pixels) = IMAGE_LIMITS;
    json!({"images": true, "max_images": max_images, "max_bytes": max_bytes, "max_pixels": max_pixels})
}

/// `reflect`'s and `capabilities`' map, from [`fantastic_ai::remote_provider::capabilities_of`]
/// with this backend's static entries ([`static_capability`]).
async fn capabilities_of<R, F, Fut>(agent_id: &AgentId, kernel: &Arc<Kernel>, rec: R, next: F)
where
    R: Send + 'static,
    F: FnOnce(R, Value) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    fantastic_ai::remote_provider::capabilities_of(agent_id, kernel, static_capability, rec, next)
        .await;
}

/// Refuse a write this backend cannot honour, AT THE WRITE, on the MERGED record —
/// then every required field, named at once.
#[must_use]
pub fn validate(meta: &Map<String, Value>, record: &Map<String, Value>) -> Option<String> {
    let mut merged = record.clone();
    for (k, v) in meta {
        merged.insert(k.clone(), v.clone());
    }
    let endpoint = merged
        .get("endpoint")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    // what the provider's record leaves to the API (a pass's max_tokens is the chat's)
    let left: Vec<&str> = server::missing(&merged)
        .into_iter()
        .filter(|f| *f != "max_tokens")
        .collect();
    if !endpoint.is_empty() && !left.is_empty() && server::models_url(&endpoint).is_none() {
        return Some(REFUSALS.render(
            "left_to_api",
            &[
                ("first", left[0]),
                ("endpoint", &endpoint),
                ("fields", &left.join(", ")),
            ],
        ));
    }
    None
}

/// How adaptive thinking is shown.
#[derive(Debug, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ThinkingDisplay {
    /// Thinking text shown, summarized.
    Summarized,
    /// Thinking text hidden.
    Omitted,
}

/// The fields an anthropic_backend record carries.
#[derive(Debug, JsonSchema)]
pub struct AnthropicRecord {
    /// The Messages API URL, e.g. https://api.anthropic.com/v1/messages.
    #[schemars(length(min = 1))]
    pub endpoint: String,
    /// The model id (absent: the call's `model`, else `default_model`).
    pub model: Option<String>,
    /// The model's input window (tokens); left out, read from the API (max_input_tokens).
    #[schemars(range(min = 1))]
    pub context_window: Option<i64>,
    /// Adaptive thinking with its text shown (summarized) or hidden (omitted).
    pub thinking_display: Option<ThinkingDisplay>,
    /// USD per million tokens by model: {<model>: {input, output, cache_read?, cache_write_5m?}}; a model with no entry is unpriced (never $0).
    pub prices: Option<std::collections::BTreeMap<String, fantastic_ai::record::ModelPrice>>,
    /// USD per million input tokens for a long-context request, for every model in prices.
    #[schemars(range(min = 0))]
    pub price_input_long_per_mtok: Option<f64>,
    /// USD per million output tokens for a long-context request, for every model in prices.
    #[schemars(range(min = 0))]
    pub price_output_long_per_mtok: Option<f64>,
    /// USD per million 1-hour cache-write input tokens, for every model in prices.
    #[schemars(range(min = 0))]
    pub price_cache_write_1h_per_mtok: Option<f64>,
    /// Prompt tokens above which a request is billed at the long-context prices.
    #[schemars(range(min = 1))]
    pub long_context_tokens: Option<i64>,
    /// A path on the file_bridge every request appends one JSON usage line to.
    #[schemars(length(min = 1))]
    pub usage_log: Option<String>,
    /// The file_bridge `usage_log` is appended through; the agent's `can` holds `append` on it.
    #[schemars(length(min = 1))]
    pub file_bridge_id: Option<String>,
    /// The read clock of the answer stream.
    #[serde(flatten)]
    pub clock: fantastic_ai::record::StreamClock,
    /// The API key's credential store and ref; absent, no key header goes out.
    pub credentials: Option<Credentials>,
    /// The memory store agent that keeps this agent's settings (e.g. a ram_store).
    pub memory_store_id: String,
    /// The models this provider lists.
    pub models: Option<Vec<String>>,
    /// How the conversation is kept in the model's view.
    pub caching: Option<fantastic_ai::record::CachingMode>,
    /// The request knobs this provider sends with every pass, loaded from its own settings (#632).
    #[serde(flatten)]
    pub knobs: fantastic_ai::record::RequestKnobs,
}

fantastic_kernel::record!(texts: crate::SCHEMA_TEXTS; AnthropicRecord);

mod declared {
    use fantastic_ai::declared::{
        Boot, Capabilities, Complete, Models, SetDefaultModel, UsageVerb,
    };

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

/// The Anthropic backend bundle.
pub struct AnthropicBundle;

#[async_trait]
impl Handler for AnthropicBundle {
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

    /// Drawn by the view every provider ships ([`fantastic_ai::provider_renderer`]).
    fn renderer(&self, _record: &Map<String, Value>) -> Option<String> {
        Some(fantastic_ai::provider_renderer(&["endpoint", "model"]))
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
        if let Call::Boot(_) = call {
            let reply = verbs::boot(agent_id, kernel).await;
            return Ok((!reply.is_null()).then_some(reply));
        }
        // EVERY OTHER VERB SETTLES BY ITS STEPS (#795): the kept usage base first (a
        // read), then the verb's own reads and writes
        let settle = fantastic_ai::steps::deferred(kernel);
        let (id, k) = (agent_id.clone(), Arc::clone(kernel));
        preload_base(
            agent_id,
            kernel,
            (call, settle),
            move |(call, settle)| async move {
                run_verb(&id, call, &k, settle).await;
            },
        )
        .await;
        Ok(None)
    }

    /// An image's bytes for a request: a `complete` header `{rid, image: {ref,
    /// media_type}}` with the bytes as the body at `data`. They are kept for the
    /// `complete` of that `rid` (one item per image, sent before it); no pass runs
    /// ([`fantastic_ai::image_bytes::on_binary`]). Every other call is `handle`'s, its
    /// body dropped.
    async fn handle_binary(
        &self,
        agent_id: &AgentId,
        call: Self::Call,
        body: Option<fantastic_kernel::outcome::Blob>,
        kernel: &Arc<Kernel>,
    ) -> Result<(Reply, Option<fantastic_kernel::outcome::Blob>), BundleError> {
        if let declared::Call::Complete(a) = &call {
            let image = a.image.as_ref();
            if let Some(r) = fantastic_ai::image_bytes::on_binary(
                kernel,
                agent_id.as_str(),
                NAME,
                &a.rid,
                image,
                body,
            ) {
                return Ok((Some(r), None));
            }
        }
        Ok((Handler::handle(self, agent_id, call, kernel).await?, None))
    }

    /// A graceful stop writes the usage total its writer still owes (#1321).
    async fn on_shutdown(
        &self,
        agent_id: &AgentId,
        kernel: &Arc<Kernel>,
    ) -> Result<(), BundleError> {
        if let Some(file) = Sidecar::of(agent_id, kernel) {
            let (me, k) = (agent_id.clone(), Arc::clone(kernel));
            fantastic_fs::off(move || file.flush(&total_counts(&me, &k).to_json())).await;
        }
        Ok(())
    }

    async fn on_delete(&self, agent_id: &AgentId, kernel: &Arc<Kernel>) -> Result<(), BundleError> {
        // this agent's counts go with it: an id re-created later starts clean
        forget_counts(kernel, agent_id.as_str());
        let (me, k) = (agent_id.clone(), Arc::clone(kernel));
        fantastic_fs::off(move || Sidecar::forget(&me, &k)).await;
        verbs::on_delete(agent_id, kernel).await;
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

/// One verb of an anthropic provider, its usage base loaded: settled by its steps.
async fn run_verb(
    agent_id: &AgentId,
    call: declared::Call,
    kernel: &Arc<Kernel>,
    settle: fantastic_ai::steps::Settle,
) {
    use declared::Call;
    let (id, k) = (agent_id.clone(), Arc::clone(kernel));
    match call {
        Call::Boot(_) => settle.reply(verbs::boot(agent_id, kernel).await),
        Call::Reflect(_) => {
            capabilities_of(
                agent_id,
                kernel,
                settle,
                move |settle, capabilities| async move {
                    settle.reply(reflect_reply(&id, &k, capabilities));
                },
            )
            .await;
        }
        // the chat's own ask: the same map `reflect` shows, with the record's model, else
        // the provider's `default_model`
        Call::Capabilities(_) => {
            fantastic_ai::remote_provider::capabilities_verb(
                agent_id,
                kernel,
                static_capability,
                settle,
            )
            .await;
        }
        Call::UsageVerb(a) => {
            // `reset` returns the counts, then zeroes them
            let out = usage_reply(agent_id, kernel);
            if a.reset == Some(true) {
                reset_counts(
                    agent_id,
                    kernel,
                    (settle, out),
                    |(settle, out)| async move {
                        settle.reply(out);
                    },
                )
                .await;
            } else {
                settle.reply(out);
            }
        }
        Call::Complete(a) => {
            // its request's images are taken by `complete_verb` before any path that can
            // refuse or fail it, so none keeps them (`fantastic_ai::image_bytes`)
            // The API is read for what the record leaves to it before a pass runs (with
            // the key read for it, a step); an API that does not answer refuses the verb,
            // naming the field. The model of the pass, as `complete` resolves it: the
            // call's, else the default.
            // the provider's own `max_tokens` knob (#632), capped by the model's maximum
            let own_max = helpers::agent_meta(agent_id, kernel)
                .get("max_tokens")
                .and_then(Value::as_i64);
            let (pid, pk) = (agent_id.clone(), Arc::clone(kernel));
            let prepare: fantastic_ai::remote_provider::Prepare =
                Box::new(move |key, args, model| {
                    Box::pin(async move {
                        let (budget, write) =
                            server::resolve(&pid, &pk, model, own_max, key.as_ref()).await?;
                        // the budget the API gave (or the capped own one): this pass's alone
                        let mut pass = serde_json::Map::new();
                        if let Some(n) = budget {
                            pass.insert("max_tokens".into(), json!(n));
                        }
                        Ok::<_, serde_json::Value>(fantastic_ai::remote_provider::Prepared {
                            args,
                            write,
                            pass,
                        })
                    })
                });
            let caller = fantastic_ai::usage::caller_of(&a.rid);
            fantastic_ai::remote_provider::complete_verb(
                agent_id,
                a,
                kernel,
                Some(KEYS),
                Some(prepare),
                move |m, key, _usage| build_provider_with(&id, &k, m, key, caller),
                settle,
            )
            .await;
        }
        Call::Models(_) => {
            let endpoint = helpers::agent_meta(agent_id, kernel)
                .get("endpoint")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            fantastic_ai::remote_provider::models_verb(
                agent_id,
                kernel,
                Some(KEYS),
                Some(move |key: Arc<dyn KeySource>| async move {
                    server::list(&endpoint, key.as_ref()).await.map(|ms| {
                        ms.iter()
                            .filter_map(|m| m.get("id").and_then(Value::as_str).map(String::from))
                            .collect()
                    })
                }),
                settle,
            )
            .await;
        }
        Call::SetDefaultModel(a) => {
            fantastic_ai::remote_provider::set_default_verb(agent_id, &a, kernel, settle).await;
        }
    }
}

/// How this backend reads its key: optional (an endpoint behind no key).
const KEYS: fantastic_ai::remote_provider::Keys = fantastic_ai::remote_provider::Keys {
    backend: NAME,
    required: false,
};

#[cfg(test)]
mod tests;

/// The descriptions of this crate's verb and record schemas, by key (#760).
pub(crate) static SCHEMA_TEXTS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/schema.txt"));

/// This crate's refusal and error texts, by key (#760).
pub(crate) static REFUSALS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/refusals.txt"));
