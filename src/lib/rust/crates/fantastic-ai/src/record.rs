//! THE RECORD an ai_core chat takes, declared once as a struct (issue #642): the
//! fields EVERY chat carries ([`AiRecord`]), and the shared pieces a provider backend's
//! own record is built from: the request knobs among them ([`RequestKnobs`], #632). The one engine ([`fantastic_kernel::verbs::check_record`])
//! judges the fields' names, types, ranges and patterns at `create_agent` /
//! `update_agent`.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// How the conversation is fitted into the window.
#[derive(Debug, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ContextStrategy {
    /// Summarise what falls out of the window.
    Compact,
    /// Drop what falls out of the window.
    Truncate,
    /// Strip the bulky parts of old messages.
    Strip,
    /// Fold the oldest spans into fold rows.
    Fold,
    /// Never shrink: an over-budget message is refused.
    None,
}

/// Which of our own call forms a model with no native dialect is written in (#944).
/// Absent: `json`. A model with a native dialect keeps it. The chat's (#1149).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CallForm {
    /// `{"name": …, "arguments": {…}}`.
    Json,
    /// The XML twin (the grammar's `xml` tags), the same calls.
    Xml,
}

impl CallForm {
    /// Its id, the dialect it names ([`crate::dialect::XML_ID`], [`crate::dialect::DEFAULT_ID`]).
    #[must_use]
    pub fn id(self) -> &'static str {
        match self {
            Self::Json => crate::dialect::DEFAULT_ID,
            Self::Xml => crate::dialect::XML_ID,
        }
    }
}

/// How the conversation is kept in the model's view. Absent: `provider_cache`.
#[derive(Debug, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CachingMode {
    /// Every stored row, in order: no autofold, no cache marks.
    None,
    /// Every stored row, in order, autofolded, with the provider's cache marks where the backend places them.
    ProviderCache,
}

/// Where a key is read from: the credential store and the ref holding `api_key`.
#[derive(Debug, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Credentials {
    /// The credential store agent.
    #[schemars(length(min = 1), regex(pattern = r"\S"))]
    pub store: String,
    /// The ref in that store.
    #[schemars(length(min = 1), regex(pattern = r"\S"))]
    #[serde(rename = "ref")]
    pub key_ref: String,
}

fn default_output_reserve() -> Option<i64> {
    Some(1024)
}

fn default_summary_tokens() -> Option<i64> {
    Some(crate::constants::SUMMARY_BUDGET)
}

fn default_summary_retries() -> Option<i64> {
    Some(crate::constants::SUMMARY_RETRIES)
}

fn default_fold_threshold() -> Option<i64> {
    Some(crate::constants::FOLD_THRESHOLD)
}

fn default_recent_n() -> Option<i64> {
    Some(6)
}

fn default_transport_retries() -> Option<i64> {
    Some(0)
}

fn default_empty_retries() -> Option<i64> {
    Some(3)
}

/// The fields EVERY ai_core agent takes, whatever its backend.
#[derive(Debug, JsonSchema)]
pub struct AiRecord {
    /// Tokens the model sees per pass.
    #[schemars(range(min = 1))]
    pub context_window: Option<i64>,
    /// Tokens of the window held back for the model's reply.
    #[schemars(range(min = 0), default = "default_output_reserve")]
    pub output_reserve: Option<i64>,
    /// Tokens a compaction's summary (`compact`, `fold`) may take; the summary is asked for in that many and one over it is asked again.
    #[schemars(range(min = 64), default = "default_summary_tokens")]
    pub summary_tokens: Option<i64>,
    /// How many times a compaction's summary that is over `summary_tokens` is asked again, shorter, before the pass fails; 0 = never.
    #[schemars(range(min = 0), default = "default_summary_retries")]
    pub summary_retries: Option<i64>,
    /// Percent of the budget (the window minus `output_reserve`) at which the conversation is compacted; a compaction brings it down to about three quarters of that.
    #[schemars(range(min = 1, max = 100), default = "default_fold_threshold")]
    pub fold_threshold: Option<i64>,
    /// How the conversation is fitted into the window.
    pub context_strategy: Option<ContextStrategy>,
    /// Which of our own call forms this chat's model writes and reads its calls in: `json` (absent) or `xml`. The chat's, whatever its provider (#1149).
    pub call_form: Option<CallForm>,
    /// Recent messages a compaction keeps verbatim.
    #[schemars(range(min = 1, max = 50), default = "default_recent_n")]
    pub recent_n: Option<i64>,
    /// A row id: the row that ends the stable prefix; it and every row before it are pinned.
    #[schemars(range(min = 1))]
    pub cache_primer_until: Option<i64>,
    /// How many times a pass whose link dropped is retried before it fails, with a 2 s, 4 s, 8 s backoff,
    /// or the wait the server states when that is longer (up to 120 s); 0 = off.
    #[schemars(range(min = 0, max = 5), default = "default_transport_retries")]
    pub transport_retries: Option<i64>,
    /// How many times an answer with no text and no call is asked again, the same request, before the pass fails; 0 = never. An answer with text and neither a call nor `done` is asked about once, unless this is 0.
    #[schemars(range(min = 0), default = "default_empty_retries")]
    pub empty_retries: Option<i64>,
    /// A system block that REPLACES the whole default one, including the how-to that teaches calls: write `{howto}` in it to keep the call grammar, `{self}` for this agent's identity, `{store}` for its memory store id; null = the default. An edit applies when the chat restarts.
    #[schemars(length(min = 1), regex(pattern = r"\S"))]
    pub system_prompt: Option<String>,
    /// The file_bridge this agent reads files THROUGH; null = none.
    #[schemars(length(min = 1), regex(pattern = r"\S"))]
    pub file_bridge_id: Option<String>,
    /// The path of the file view `file_bridge_id` names, read through that view as the system block (it REPLACES the default one: write `{howto}` in it to keep the call grammar); null = none. An edit of the file applies when the chat restarts.
    #[schemars(length(min = 1), regex(pattern = r"\S"))]
    pub system_prompt_file: Option<String>,
    /// Text placed BEFORE the system block; null = nothing. An edit applies when the chat restarts.
    #[schemars(length(min = 1), regex(pattern = r"\S"))]
    pub pre_system_prompt: Option<String>,
    /// Text placed AFTER the system block; null = nothing. An edit applies when the chat restarts.
    #[schemars(length(min = 1), regex(pattern = r"\S"))]
    pub post_system_prompt: Option<String>,
    /// Bytes of one image, lowering what the model takes; null = the model's.
    #[schemars(range(min = 1))]
    pub image_max_bytes: Option<i64>,
    /// Pixels of one image, lowering what the model takes; null = the model's.
    #[schemars(range(min = 1))]
    pub image_max_pixels: Option<i64>,
    /// What the chat's provider says its model can do; written by the chat itself.
    pub provider_capabilities: Option<ProviderCapabilities>,
    /// THE REPEAT CHECK (#1192): cut an answer that repeats itself, by model id; `all_models` for every model, a model's own keys overriding it; absent = off.
    pub repeat_check: Option<std::collections::BTreeMap<String, crate::repeat_check::Config>>,
}

fn default_image_bytes() -> Option<i64> {
    Some(5_000_000)
}

fn default_image_pixels() -> Option<i64> {
    Some(1_150_000)
}

/// What a provider says one of its models takes of images.
#[derive(Debug, JsonSchema)]
pub struct ImageCapabilities {
    /// Does the model take images?
    pub images: Option<bool>,
    /// How many images one request may carry; null = no bound.
    #[schemars(range(min = 1))]
    pub max_images: Option<i64>,
    /// The bytes of one image.
    #[schemars(range(min = 1), default = "default_image_bytes")]
    pub max_bytes: Option<i64>,
    /// The pixels of one image.
    #[schemars(range(min = 1), default = "default_image_pixels")]
    pub max_pixels: Option<i64>,
}

/// The chat's `provider_capabilities`: the provider and model asked, and the model's entry.
#[derive(Debug, JsonSchema)]
pub struct ProviderCapabilities {
    /// The provider asked.
    pub provider: Option<String>,
    /// The model asked about.
    pub model: Option<String>,
    /// The model's entry (empty when it has none).
    pub capabilities: Option<ImageCapabilities>,
}

/// The declaration of a model's image capabilities, for a reader of one entry
/// ([`fantastic_kernel::RecordDecl::get`]: the entry's value, else the declared default).
pub mod image_caps {
    fantastic_kernel::record!(texts: crate::SCHEMA_TEXTS; ImageCapabilities);
    use super::ImageCapabilities;
}

/// The declaration of the fields every ai_core agent takes, for a reader of one of them
/// ([`fantastic_kernel::RecordDecl::get`]: the record's value, else the declared default).
pub mod ai {
    fantastic_kernel::record!(texts: crate::SCHEMA_TEXTS; AiRecord);
    use super::AiRecord;
}

/// The record's `pre_system_prompt` / `post_system_prompt`, as declared (text with a
/// non-space character, or absent).
#[must_use]
pub fn record_wrap_prompt(meta: &Map<String, Value>, name: &str) -> Option<String> {
    meta.get(name).and_then(Value::as_str).map(str::to_string)
}

/// The record's own `system_prompt`, as declared (text with a non-space character, or
/// absent). Precedence at a pass: the per-call argument > this > the default block.
#[must_use]
pub fn record_system_prompt(meta: &Map<String, Value>) -> Option<String> {
    meta.get("system_prompt")
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// What one model costs, USD per million tokens.
#[derive(Debug, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ModelPrice {
    /// Per million input tokens.
    #[schemars(range(min = 0))]
    pub input: f64,
    /// Per million output tokens.
    #[schemars(range(min = 0))]
    pub output: f64,
    /// Per million cache-read input tokens.
    #[schemars(range(min = 0))]
    pub cache_read: Option<f64>,
    /// Per million 5-minute cache-write input tokens.
    #[schemars(range(min = 0))]
    pub cache_write_5m: Option<f64>,
}

/// What a provider backend's record carries beside the fields of its own server: the
/// models it lists, what they cost and the window it serves. Flattened into each
/// backend's record.
#[derive(Debug, JsonSchema)]
pub struct ProviderRecord {
    /// The names this provider lists in `models`.
    pub models: Option<Vec<String>>,
    /// What each model costs, by model name; a model with no entry is unpriced (never $0).
    pub prices: Option<std::collections::BTreeMap<String, ModelPrice>>,
    /// The model's window (tokens).
    #[schemars(range(min = 1))]
    pub context_window: Option<i64>,
}

/// THE EFFORT (#965): how much a model thinks, in our own four levels. A provider sets it
/// on its record (#632) and every request it sends carries it; each backend maps it to its
/// own server's control in its mapper, and one with no such control ignores it and says so
/// in its `reflect`.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum Effort {
    /// Low.
    Low,
    /// Medium.
    Medium,
    /// High.
    High,
    /// Maximum: a backend whose top level is lower sends its top.
    Max,
}

impl Effort {
    /// The level's name, as the record and the request carry it.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Effort::Low => "low",
            Effort::Medium => "medium",
            Effort::High => "high",
            Effort::Max => "max",
        }
    }

    /// This level on a backend whose levels end at `top`: above it, `top`.
    #[must_use]
    pub fn at_most(self, top: Effort) -> Effort {
        self.min(top)
    }
}

/// The pass's effort, as `complete` lays the request's knobs over the provider's record:
/// `None` when the request carries none (the backend then sends no control at all).
#[must_use]
pub fn effort_of(meta: &Map<String, Value>) -> Option<Effort> {
    meta.get("effort")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
}

/// THE REQUEST KNOBS (#632): what a PROVIDER sends with each request, loaded from its own
/// settings and flattened into each backend's record. Two chats that need different knobs
/// use two providers. A knob the provider leaves out is the backend's own default; a
/// backend whose server takes no such knob does not send it.
#[derive(Debug, Clone, Default, Serialize, Deserialize, JsonSchema)]
pub struct RequestKnobs {
    /// Sampling temperature.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f64>,
    /// Nucleus sampling.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub top_p: Option<f64>,
    /// Top-k sampling.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub top_k: Option<i64>,
    /// Min-p sampling.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_p: Option<f64>,
    /// How much the model thinks: low | medium | high | max; each backend maps it to its own control, absent sends none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<Effort>,
    /// Presence penalty.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub presence_penalty: Option<f64>,
    /// Frequency penalty.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frequency_penalty: Option<f64>,
    /// Repetition penalty.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repetition_penalty: Option<f64>,
    /// No n-gram of this size repeats.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub no_repeat_ngram_size: Option<i64>,
    /// Sampling seed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seed: Option<i64>,
    /// Stop sequences.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop: Option<Vec<String>>,
    /// A pass's output budget (tokens); unset, the backend's default for its server.
    #[schemars(range(min = 1))]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<i64>,
}

/// The names of the [`RequestKnobs`], in declaration order.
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

/// The knobs a provider's record sets (a null is unset).
#[must_use]
pub fn knobs_of(meta: &Map<String, Value>) -> Map<String, Value> {
    KNOBS
        .iter()
        .filter_map(|k| {
            meta.get(*k)
                .filter(|v| !v.is_null())
                .map(|v| ((*k).to_string(), v.clone()))
        })
        .collect()
}

/// THE THINKING CAP (#782, #860) of a pass whose knobs (or record) are `meta`: half its
/// `max_tokens`, so the cap sits below it and can fire; `None` when it names no
/// `max_tokens`, or when half of it is under one token.
#[must_use]
pub fn thinking_cap(meta: &Map<String, Value>) -> Option<i64> {
    meta.get("max_tokens")
        .and_then(Value::as_i64)
        .map(|m| m.div_euclid(2))
        .filter(|half| *half >= 1)
}

/// The schema of a positive number of seconds, or none, with its declared `default`.
#[must_use]
pub fn positive_seconds_of(default: f64) -> schemars::schema::Schema {
    serde_json::from_value(serde_json::json!({
        "type": ["number", "null"],
        "exclusiveMinimum": 0,
        "default": default,
    }))
    .expect("a number schema")
}

/// The schema of a positive number of seconds, or none, whose default another field names.
pub fn positive_seconds(_gen: &mut schemars::gen::SchemaGenerator) -> schemars::schema::Schema {
    serde_json::from_value(serde_json::json!({
        "type": ["number", "null"],
        "exclusiveMinimum": 0,
    }))
    .expect("a number schema")
}

fn default_stream_idle() -> Option<f64> {
    Some(60.0)
}

/// The read clock of a provider's answer stream, flattened into each provider backend's record.
#[derive(Debug, JsonSchema)]
pub struct StreamClock {
    /// The read clock on the answer stream: seconds with no byte from the server (headers included) before the pass is judged stalled and ends with an error row. A bound BETWEEN bytes, never a widened send ceiling.
    #[schemars(range(min = 0.001), default = "default_stream_idle")]
    pub stream_idle_seconds: f64,
}

/// The declaration of the stream clock, for a reader of it
/// ([`fantastic_kernel::RecordDecl::get`]: the record's value, else the declared default).
pub mod clock {
    fantastic_kernel::record!(texts: crate::SCHEMA_TEXTS; StreamClock);
    use super::StreamClock;
}
