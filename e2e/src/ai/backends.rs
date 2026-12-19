//! THE PLUG POINT — one definition of "which model, reached how".
//!
//! A per-probe `if BACKEND == …` is branches that drift independently: a probe that
//! never reads its endpoint variable dies on a 401 while its siblings run fine against
//! the same server. So the choice lives HERE, once. A probe asks for [`backend`] and
//! gets an object that knows how to describe itself as a record and what it needs
//! before it can run ([`Backend::blockers`]).
//!
//! NO PROVIDER IS BUILT HERE: the kernel builds an agent's provider for every pass from
//! its live record.
//!
//! NO DEFAULTS THAT REACH A NETWORK. The substrate refuses to guess a model or an
//! endpoint and so does this: an unset `FANTASTIC_AI_MODEL` is an error naming the
//! variable, never a guess that quietly measures the wrong model. The think budget is
//! the suite's ONE constant ([`crate::suite::THINK_BUDGET`]), not a second copy.

use crate::stores::{credentials, KEYED};

/// The env var a plug's key is read from, by its ref (`responses`, `vllm`, `anthropic`).
fn key_var(r: &str) -> &'static str {
    KEYED
        .iter()
        .find(|(name, _, _)| *name == r)
        .map_or("", |(_, var, _)| *var)
}
use crate::suite::THINK_BUDGET;
use crate::Result;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;

/// The caching modes the anthropic backend takes (`none` sends every row with no
/// marks, `provider_cache` reuses the prompt prefix the provider caches).
pub const ANTHROPIC_CACHING: [&str; 2] = ["none", "provider_cache"];

/// What reads the environment: a closure, so a test hands its own.
pub type Env<'a> = &'a dyn Fn(&str) -> Option<String>;

/// One inference plug: how to CREATE it, and what it needs first.
#[derive(Debug)]
pub struct Backend {
    /// `ollama`, `responses`, `vllm`, `anthropic`, `foundation_models`.
    pub name: String,
    /// The bundle that is the provider.
    pub handler_module: String,
    /// The model (empty for a plug that names none).
    pub model: String,
    /// Record fields beyond `handler_module`/`model` (endpoint, sidecars).
    pub extra: Map<String, Value>,
    /// Env vars that must be set, with the reason, checked before any pass.
    pub requires: Vec<(String, String)>,
    /// The ref this plug's key is read from in the run's `creds` store, or `None` for
    /// a keyless plug. The backend never reads the environment: the STORE does.
    pub key_ref: Option<String>,
    /// A plug whose record names no model for any role (Apple's on-device model).
    pub no_model: bool,
    roles: Mutex<BTreeMap<String, String>>,
    /// First-asked order of `roles`.
    order: Mutex<Vec<String>>,
}

/// The same name as a role key: any non-alphanumeric char becomes `_`, upper-cased.
fn role_key(role: &str) -> String {
    role.chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect::<String>()
        .to_uppercase()
}

impl Backend {
    /// A plug with these parts.
    #[must_use]
    pub fn new(name: &str, handler_module: &str, model: &str) -> Self {
        Self {
            name: name.into(),
            handler_module: handler_module.into(),
            model: model.into(),
            extra: Map::new(),
            requires: Vec::new(),
            key_ref: None,
            no_model: false,
            roles: Mutex::new(BTreeMap::new()),
            order: Mutex::new(Vec::new()),
        }
    }

    /// The plug a SCRIPTED model (a `mocks` server at `url`) is reached through: every field
    /// the backend would otherwise probe is SET (endpoint, window, kv slots), so a probe of
    /// the server is a bug. The one owner of that plug (the scripted harness tests, E190 on).
    #[must_use]
    pub fn scripted(url: &str, model: &str) -> Self {
        let mut b = Self::new("vllm", "vllm_backend.tools", model);
        for (k, v) in [
            ("endpoint", json!(url)),
            ("max_tokens", json!(4096)),
            ("context_window", json!(262_144)),
            ("kv_slots", json!(4)),
            ("kv_overflow", json!("evict")),
        ] {
            b.extra.insert(k.into(), v);
        }
        b
    }

    /// The model a ROLE gets. `FANTASTIC_AI_MODEL` is the default for every AI;
    /// `FANTASTIC_AI_MODEL_<ROLE>` overrides it for that role only. Roles are plain
    /// strings, none is hard-coded, and an unknown role or an empty override gets the
    /// default. A plug that names no model names none for any role.
    #[must_use]
    pub fn model_for_with(&self, role: Option<&str>, env: Env<'_>) -> String {
        let Some(role) = role.filter(|r| !r.is_empty()) else {
            return self.model.clone();
        };
        if self.model.is_empty() {
            return self.model.clone();
        }
        let model = env(&format!("FANTASTIC_AI_MODEL_{}", role_key(role)))
            .filter(|m| !m.is_empty())
            .unwrap_or_else(|| self.model.clone());
        if self
            .roles
            .lock()
            .expect("roles")
            .insert(role.to_string(), model.clone())
            .is_none()
        {
            self.order.lock().expect("roles").push(role.to_string());
        }
        model
    }

    /// [`Backend::model_for_with`] over this process's environment.
    #[must_use]
    pub fn model_for(&self, role: Option<&str>) -> String {
        self.model_for_with(role, &|k| std::env::var(k).ok())
    }

    /// `(role, model)` for each role asked about so far, in first-asked order — a probe
    /// prints it as its "role -> model" header.
    #[must_use]
    pub fn roles_used(&self) -> Vec<(String, String)> {
        let roles = self.roles.lock().expect("roles");
        self.order
            .lock()
            .expect("roles")
            .iter()
            .map(|r| (r.clone(), roles[r].clone()))
            .collect()
    }

    /// The record fields for `create_agent`. Merged over by the probe's own wiring
    /// (grants, ids), never the reverse. With a `role`, `model` is that role's.
    #[must_use]
    pub fn record(&self, role: Option<&str>, overrides: &Map<String, Value>) -> Map<String, Value> {
        let mut meta = Map::new();
        meta.insert("handler_module".into(), json!(self.handler_module));
        if !self.no_model {
            meta.insert("model".into(), json!(self.model_for(role)));
        }
        meta.extend(self.extra.clone());
        if let Some(r) = &self.key_ref {
            // THE KEY, by reference: the backend reads it from `creds` per request.
            meta.insert("credentials".into(), credentials(r));
        }
        meta.extend(overrides.clone());
        meta
    }

    /// What would make a run fail for a reason that is NOT the substrate.
    #[must_use]
    pub fn blockers_with(&self, env: Env<'_>) -> Vec<String> {
        self.requires
            .iter()
            .filter(|(var, _)| !env(var).is_some_and(|v| !v.is_empty()))
            .map(|(var, why)| format!("{var} is unset — {why}"))
            .collect()
    }

    /// [`Backend::blockers_with`] over this process's environment.
    #[must_use]
    pub fn blockers(&self) -> Vec<String> {
        self.blockers_with(&|k| std::env::var(k).ok())
    }
}

fn model_or_die(name: &str, env: Env<'_>) -> Result<String> {
    env("FANTASTIC_AI_MODEL").filter(|m| !m.is_empty()).ok_or_else(|| {
        format!(
            "FANTASTIC_AI_MODEL is unset. The substrate refuses to guess a model and so does this launcher — a \
             guessed default is how a run ends up measuring something other than what you meant. Set it, e.g.\n  \
             FANTASTIC_AI_MODEL=<model {name} serves>"
        )
        .into()
    })
}

fn nonempty(env: Env<'_>, k: &str) -> Option<String> {
    env(k).filter(|v| !v.is_empty())
}

fn max_tokens(env: Env<'_>, default: u64) -> Result<u64> {
    match nonempty(env, "MAX_TOKENS") {
        None => Ok(default),
        Some(v) => v
            .trim()
            .parse()
            .map_err(|_| format!("MAX_TOKENS={v:?} is not a number").into()),
    }
}

fn int(env: Env<'_>, k: &str) -> Result<Option<i64>> {
    match nonempty(env, k) {
        None => Ok(None),
        Some(v) => v
            .trim()
            .parse()
            .map(Some)
            .map_err(|_| format!("{k}={v:?} is not a number").into()),
    }
}

/// The sampling knobs beside this file: `sampling.default.json` (committed defaults)
/// overlaid by `sampling.json` (gitignored local override). They are request knobs,
/// so the chat's record carries them. No model-specific values in code.
fn runner_params(dir: &std::path::Path) -> Map<String, Value> {
    let mut out = Map::new();
    for f in ["sampling.default.json", "sampling.json"] {
        let Ok(text) = std::fs::read_to_string(dir.join(f)) else {
            continue;
        };
        let Ok(Value::Object(m)) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        out.extend(
            m.into_iter()
                .filter(|(k, v)| !k.starts_with('_') && !v.is_null()),
        );
    }
    out.retain(|_, v| !v.is_null());
    out
}

fn backends_dir() -> PathBuf {
    crate::harness().backends.clone()
}

fn req(var: &str, why: &str) -> (String, String) {
    (var.to_string(), why.to_string())
}

/// An Ollama server: its URL is the operator's to name (no host guessed); the window
/// it LOADS the model with is `num_ctx` — ollama's own default is not in its API — so a
/// run names it (`CTX`), and the kernel folds at the same window.
fn ollama(env: Env<'_>) -> Result<Backend> {
    let mut b = Backend::new(
        "ollama",
        "ollama_backend.tools",
        &model_or_die("ollama", env)?,
    );
    if let Some(ep) = nonempty(env, "OLLAMA_ENDPOINT") {
        b.extra.insert("endpoint".into(), json!(ep));
    }
    if let Some(ctx) = int(env, "CTX")? {
        b.extra.insert("num_ctx".into(), json!(ctx));
        b.extra.insert("context_window".into(), json!(ctx));
    }
    b.requires = vec![
        req(
            "OLLAMA_ENDPOINT",
            "the ollama server URL (e.g. http://127.0.0.1:11434); no host is guessed",
        ),
        req(
            "CTX",
            "the window ollama loads the model with (num_ctx); its default is not in its API",
        ),
    ];
    Ok(b)
}

/// The OpenAI Responses wire (`…/v1/responses`). Its URL is the operator's to name —
/// nothing guessed, the plug refuses to run without it. NO knobs from the JSON beside
/// this file: `no_repeat_ngram_size` and `repetition_penalty` are vLLM sampling fields,
/// not Responses fields.
fn responses(env: Env<'_>) -> Result<Backend> {
    let mut b = Backend::new(
        "responses",
        "responses_backend.tools",
        &model_or_die("responses", env)?,
    );
    b.extra
        .insert("max_tokens".into(), json!(max_tokens(env, THINK_BUDGET)?));
    if let Some(ep) = nonempty(env, "RESPONSES_ENDPOINT") {
        b.extra.insert("endpoint".into(), json!(ep));
    }
    b.key_ref = Some("responses".into());
    b.requires = vec![
        req(
            "RESPONSES_ENDPOINT",
            "the full …/v1/responses URL; no host is guessed",
        ),
        req(
            key_var("responses"),
            "the `creds` store reads the key from it",
        ),
    ];
    Ok(b)
}

/// An OpenAI Chat Completions server (`…/v1/chat/completions`): OpenAI itself or any
/// OpenAI-compatible endpoint (Bedrock's OpenAI wire). Reached DIRECTLY: its URL is the
/// operator's to name, the key is read by the `creds` store (`OPENAI_API_KEY`). A server
/// with no `/models` cannot name its window, so the run names it (`CTX`). Its sampling
/// knobs (`temperature`, `top_p`) come from the sampling files beside this file — the
/// chat's own knobs, never defaulted in code.
fn openai(env: Env<'_>, params: &Map<String, Value>) -> Result<Backend> {
    let mut b = Backend::new(
        "openai",
        "openai_backend.tools",
        &model_or_die("openai", env)?,
    );
    b.extra
        .insert("max_tokens".into(), json!(max_tokens(env, THINK_BUDGET)?));
    if let Some(ep) = nonempty(env, "OPENAI_ENDPOINT") {
        b.extra.insert("endpoint".into(), json!(ep));
    }
    if let Some(ctx) = int(env, "CTX")? {
        b.extra.insert("context_window".into(), json!(ctx));
    }
    for knob in ["temperature", "top_p"] {
        if let Some(v) = params.get(knob) {
            b.extra.insert(knob.into(), v.clone());
        }
    }
    b.key_ref = Some("openai".into());
    b.requires = vec![
        req(
            "OPENAI_ENDPOINT",
            "the server's /v1 URL; no host is guessed",
        ),
        req(key_var("openai"), "the `creds` store reads the key from it"),
    ];
    Ok(b)
}

/// A vLLM server reached DIRECTLY (no proxy) — its `/v1` URL, the served model, and the
/// KV-cache session table's size and rotation policy are all the operator's to name:
/// the backend requires every one of them, and so does this plug. THE KEY is optional
/// on a vLLM record: a run that exports `VLLM_API_KEY` names the `vllm` ref, one that
/// does not names none and the server is reached keyless.
fn vllm(env: Env<'_>, params: &Map<String, Value>) -> Result<Backend> {
    let mut b = Backend::new("vllm", "vllm_backend.tools", &model_or_die("vllm", env)?);
    b.extra
        .insert("max_tokens".into(), json!(max_tokens(env, THINK_BUDGET)?));
    if let Some(ep) = nonempty(env, "VLLM_ENDPOINT") {
        b.extra.insert("endpoint".into(), json!(ep));
    }
    if let Some(slots) = int(env, "VLLM_KV_SLOTS")? {
        b.extra.insert("kv_slots".into(), json!(slots));
    }
    if let Some(o) = nonempty(env, "VLLM_KV_OVERFLOW") {
        b.extra.insert("kv_overflow".into(), json!(o));
    }
    // A server with no `/models` (Bedrock's OpenAI wire) cannot name its window: the run
    // names it (`CTX`, as for ollama), so the plug never probes for it.
    if let Some(ctx) = int(env, "CTX")? {
        b.extra.insert("context_window".into(), json!(ctx));
    }
    // How the server names the thinking budget (#207): vllm (default), strata, llamacpp.
    if let Some(d) = nonempty(env, "VLLM_DIALECT") {
        b.extra.insert("server_dialect".into(), json!(d));
    }
    // The runner knobs: `no_repeat_ngram_size` and `repetition_penalty` are the
    // measured fix for the CoT-repetition loop. The thinking cap is ai-core's: half the
    // chat's `max_tokens` (#782, #860).
    for knob in ["no_repeat_ngram_size", "repetition_penalty"] {
        if let Some(v) = params.get(knob) {
            b.extra.insert(knob.into(), v.clone());
        }
    }
    b.key_ref = nonempty(env, key_var("vllm")).map(|_| "vllm".to_string());
    b.requires = vec![
        req("VLLM_ENDPOINT", "the vLLM /v1 URL; no host is guessed"),
        req(
            "VLLM_KV_SLOTS",
            "how many conversations may be live on the endpoint",
        ),
        req(
            "VLLM_KV_OVERFLOW",
            "evict (rotate the LRU out) or reject (refuse the newcomer)",
        ),
    ];
    Ok(b)
}

/// The Anthropic Messages wire (`…/v1/messages`). The URL is the operator's to name;
/// the key is read by the `creds` store (`ANTHROPIC_API_KEY`) at use time. Prices are
/// the operator's to name, per model: the backend has no default.
fn anthropic(env: Env<'_>) -> Result<Backend> {
    let caching = nonempty(env, "ANTHROPIC_CACHING").unwrap_or_else(|| "provider_cache".into());
    if !ANTHROPIC_CACHING.contains(&caching.as_str()) {
        return Err(format!(
            "ANTHROPIC_CACHING={caching:?} is not a caching mode; one of {}",
            ANTHROPIC_CACHING.join(" | ")
        )
        .into());
    }
    let model = model_or_die("anthropic", env)?;
    let mut b = Backend::new("anthropic", "anthropic_backend.tools", &model);
    // no max_tokens unless the operator names one: the backend's own default applies (#870)
    if nonempty(env, "MAX_TOKENS").is_some() {
        b.extra
            .insert("max_tokens".into(), json!(max_tokens(env, 0)?));
    }
    b.extra.insert("caching".into(), json!(caching));
    if let Some(ep) = nonempty(env, "ANTHROPIC_ENDPOINT") {
        b.extra.insert("endpoint".into(), json!(ep));
    }
    let price = |k: &str| -> Result<Option<f64>> {
        match nonempty(env, k) {
            None => Ok(None),
            Some(v) => v
                .trim()
                .parse()
                .map(Some)
                .map_err(|_| format!("{k}={v:?} is not a number").into()),
        }
    };
    if let (Some(i), Some(o)) = (
        price("ANTHROPIC_PRICE_INPUT_PER_MTOK")?,
        price("ANTHROPIC_PRICE_OUTPUT_PER_MTOK")?,
    ) {
        b.extra
            .insert("prices".into(), json!({ model: {"input": i, "output": o} }));
    }
    b.key_ref = Some("anthropic".into());
    b.requires = vec![
        req(
            "ANTHROPIC_ENDPOINT",
            "the full …/v1/messages URL; no host is guessed",
        ),
        req(
            key_var("anthropic"),
            "the `creds` store reads the key from it",
        ),
    ];
    Ok(b)
}

/// Apple's on-device model (rust only). Its record names no model, endpoint or key: the
/// backend refuses them. THE FM SYSTEM BLOCK is the record's `system_prompt`, which
/// replaces the default block on every pass: the on-device window is 4096 tokens and
/// the default block does not fit it, so every pass would be refused
/// `context_insufficient` before the model ran. The file keeps the default block's
/// essentials only.
fn foundation_models(dir: &std::path::Path) -> Result<Backend> {
    let prompt = std::fs::read_to_string(dir.join("foundation_models.prompt.md"))?;
    let mut b = Backend::new("foundation_models", "foundation_models_backend.tools", "");
    b.no_model = true;
    b.extra.insert("system_prompt".into(), json!(prompt));
    Ok(b)
}

/// The plugs there are.
pub const REGISTRY: [&str; 6] = [
    "anthropic",
    "foundation_models",
    "ollama",
    "openai",
    "responses",
    "vllm",
];

/// Resolve the plug `name` against `env`, the sampling files in `dir`.
///
/// # Errors
/// An unknown name, an unset `FANTASTIC_AI_MODEL`, or a malformed number.
pub fn backend_in(name: &str, env: Env<'_>, dir: &std::path::Path) -> Result<Backend> {
    let mut b = match name {
        "ollama" => ollama(env),
        "openai" => openai(env, &runner_params(dir)),
        "responses" => responses(env),
        "vllm" => vllm(env, &runner_params(dir)),
        "anthropic" => anthropic(env),
        "foundation_models" => foundation_models(dir),
        other => Err(format!("unknown BACKEND {other:?}; known: {}", REGISTRY.join(" | ")).into()),
    }?;
    // which of our own call forms the CHAT's model is written in (#944, #1149), whatever
    // the plug: absent, json. `split_record` puts it on the chat, never the provider.
    if let Some(f) = nonempty(env, "CALL_FORM") {
        b.extra.insert("call_form".into(), json!(f));
    }
    // the chat's repeat check (#1192), as JSON: `{"all_models": {}}` turns it on
    if let Some(r) = nonempty(env, "REPEAT_CHECK") {
        let v: Value =
            serde_json::from_str(&r).map_err(|e| format!("REPEAT_CHECK is not JSON: {e}"))?;
        b.extra.insert("repeat_check".into(), v);
    }
    Ok(b)
}

/// Resolve the backend. NAMED explicitly or via `BACKEND` — never guessed: a default
/// backend that is not installed makes the failure look like a substrate fault
/// instead of an unset variable.
///
/// # Errors
/// An unnamed or unknown backend, or what [`backend_in`] refuses.
pub fn backend(name: Option<&str>) -> Result<Backend> {
    let env = |k: &str| std::env::var(k).ok();
    let name = match name {
        Some(n) => n.to_string(),
        None => env("BACKEND")
            .filter(|b| !b.is_empty())
            .ok_or_else(|| format!("BACKEND is unset. Name it: {}", REGISTRY.join(" | ")))?,
    };
    backend_in(&name, &env, &backends_dir())
}

/// Why an Anthropic endpoint is wrong, or `None` when it is the Messages URL. The
/// backend posts to the endpoint as given, so it must be the full `…/v1/messages` URL
/// over http(s).
#[must_use]
pub fn anthropic_endpoint_problem(endpoint: &str) -> Option<String> {
    let Some((scheme, rest)) = endpoint.split_once("://") else {
        return Some(format!(
            "ANTHROPIC_ENDPOINT must be an http(s) URL, got {endpoint:?}"
        ));
    };
    let after = rest.split(['?', '#']).next().unwrap_or("");
    let (netloc, path) = after
        .split_once('/')
        .map_or((after, String::new()), |(n, p)| (n, format!("/{p}")));
    if !matches!(scheme.to_lowercase().as_str(), "http" | "https") || netloc.is_empty() {
        return Some(format!(
            "ANTHROPIC_ENDPOINT must be an http(s) URL, got {endpoint:?}"
        ));
    }
    if !path.trim_end_matches('/').ends_with("/v1/messages") {
        return Some(format!(
            "ANTHROPIC_ENDPOINT must be the full …/v1/messages URL, got {endpoint:?}"
        ));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env_of(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let m: BTreeMap<String, String> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect();
        move |k| m.get(k).cloned()
    }

    fn dir() -> PathBuf {
        crate::crate_root().join("backends")
    }

    #[test]
    fn a_model_is_named_never_guessed() {
        let e = env_of(&[]);
        let err = backend_in("vllm", &e, &dir()).unwrap_err().to_string();
        assert!(err.starts_with("FANTASTIC_AI_MODEL is unset."), "{err}");
        let err = backend_in("nope", &e, &dir()).unwrap_err().to_string();
        assert_eq!(err, "unknown BACKEND \"nope\"; known: anthropic | foundation_models | ollama | openai | responses | vllm");
    }

    #[test]
    fn the_blockers_name_each_unset_variable() {
        let e = env_of(&[
            ("FANTASTIC_AI_MODEL", "m"),
            ("VLLM_ENDPOINT", "http://h:1/v1"),
        ]);
        let b = backend_in("vllm", &e, &dir()).unwrap();
        assert_eq!(
            b.blockers_with(&e),
            [
                "VLLM_KV_SLOTS is unset — how many conversations may be live on the endpoint",
                "VLLM_KV_OVERFLOW is unset — evict (rotate the LRU out) or reject (refuse the newcomer)",
            ]
        );
        let full = env_of(&[
            ("FANTASTIC_AI_MODEL", "m"),
            ("VLLM_ENDPOINT", "http://h:1/v1"),
            ("VLLM_KV_SLOTS", "4"),
            ("VLLM_KV_OVERFLOW", "evict"),
        ]);
        let b = backend_in("vllm", &full, &dir()).unwrap();
        assert!(b.blockers_with(&full).is_empty());
        // an EMPTY variable is unset
        let empty = env_of(&[("VLLM_KV_SLOTS", "")]);
        assert_eq!(b.blockers_with(&empty).len(), 3);
        let r = backend_in("responses", &env_of(&[("FANTASTIC_AI_MODEL", "m")]), &dir()).unwrap();
        let why: Vec<String> = r
            .blockers_with(&env_of(&[]))
            .into_iter()
            .map(|s| s.split(" — ").next().unwrap().to_string())
            .collect();
        assert_eq!(
            why,
            ["RESPONSES_ENDPOINT is unset", "OPENAI_API_KEY is unset"]
        );
    }

    #[test]
    fn a_vllm_record_carries_its_endpoint_budget_and_sampling_knobs() {
        let e = env_of(&[
            ("FANTASTIC_AI_MODEL", "m"),
            ("VLLM_ENDPOINT", "http://h:1/v1"),
            ("VLLM_KV_SLOTS", "4"),
            ("VLLM_KV_OVERFLOW", "evict"),
            ("VLLM_API_KEY", "k"),
        ]);
        let b = backend_in("vllm", &e, &dir()).unwrap();
        let rec = b.record(None, &Map::new());
        assert_eq!(rec["handler_module"], "vllm_backend.tools");
        assert_eq!(
            (rec["model"].as_str(), rec["endpoint"].as_str()),
            (Some("m"), Some("http://h:1/v1"))
        );
        assert_eq!(
            (rec["kv_slots"].as_i64(), rec["max_tokens"].as_u64()),
            (Some(4), Some(THINK_BUDGET))
        );
        assert_eq!(rec["credentials"], json!({"store": "creds", "ref": "vllm"}));
        // the committed sampling file's knobs ride on the record
        let committed = runner_params(&dir());
        for k in ["no_repeat_ngram_size", "repetition_penalty"] {
            assert_eq!(rec.get(k), committed.get(k), "{k}");
        }
        // no CTX: the window is the server's to name; CTX names it, so a server with no
        // `/models` (Bedrock) is never probed
        assert!(rec.get("context_window").is_none());
        let ctx = env_of(&[("FANTASTIC_AI_MODEL", "m"), ("CTX", "262144")]);
        assert_eq!(
            backend_in("vllm", &ctx, &dir())
                .unwrap()
                .record(None, &Map::new())["context_window"],
            262_144
        );
        // a keyless run names no credentials
        let keyless = env_of(&[("FANTASTIC_AI_MODEL", "m")]);
        assert!(backend_in("vllm", &keyless, &dir())
            .unwrap()
            .record(None, &Map::new())
            .get("credentials")
            .is_none());
        // MAX_TOKENS names the budget; overrides win over the plug
        let e2 = env_of(&[("FANTASTIC_AI_MODEL", "m"), ("MAX_TOKENS", "1000")]);
        let mut o = Map::new();
        o.insert("model".into(), json!("other"));
        let rec = backend_in("vllm", &e2, &dir()).unwrap().record(None, &o);
        assert_eq!(
            (rec["max_tokens"].as_u64(), rec["model"].as_str()),
            (Some(1000), Some("other"))
        );
    }

    #[test]
    fn call_form_reaches_every_plug_and_lands_on_the_chat() {
        for name in ["ollama", "openai", "responses", "vllm", "anthropic"] {
            let e = env_of(&[("FANTASTIC_AI_MODEL", "m"), ("CALL_FORM", "xml")]);
            let rec = backend_in(name, &e, &dir())
                .unwrap()
                .record(None, &Map::new());
            assert_eq!(rec["call_form"], json!("xml"), "{name}: {rec:?}");
            let (prov, chat) = crate::ai::connect::split_record(&rec, &Map::new());
            assert!(
                prov.get("call_form").is_none(),
                "{name}: the provider takes no call form: {prov:?}"
            );
            assert_eq!(chat["call_form"], json!("xml"), "{name}: {chat:?}");
            let rec = backend_in(name, &env_of(&[("FANTASTIC_AI_MODEL", "m")]), &dir())
                .unwrap()
                .record(None, &Map::new());
            assert!(rec.get("call_form").is_none(), "{name}: {rec:?}");
        }
    }

    #[test]
    fn repeat_check_reaches_every_plug_and_lands_on_the_chat() {
        for name in ["ollama", "openai", "responses", "vllm", "anthropic"] {
            let e = env_of(&[
                ("FANTASTIC_AI_MODEL", "m"),
                ("REPEAT_CHECK", r#"{"all_models": {}}"#),
            ]);
            let rec = backend_in(name, &e, &dir())
                .unwrap()
                .record(None, &Map::new());
            let (prov, chat) = crate::ai::connect::split_record(&rec, &Map::new());
            assert!(prov.get("repeat_check").is_none(), "{name}: {prov:?}");
            assert_eq!(
                chat["repeat_check"],
                json!({"all_models": {}}),
                "{name}: {chat:?}"
            );
        }
        let bad = env_of(&[("FANTASTIC_AI_MODEL", "m"), ("REPEAT_CHECK", "on")]);
        assert!(backend_in("openai", &bad, &dir()).is_err());
    }

    #[test]
    fn a_role_gets_its_own_model_when_one_is_named() {
        let e = env_of(&[
            ("FANTASTIC_AI_MODEL", "base"),
            ("FANTASTIC_AI_MODEL_SUB_AI", "small"),
        ]);
        let b = backend_in("ollama", &e, &dir()).unwrap();
        assert_eq!(b.model_for_with(Some("sub-ai"), &e), "small");
        assert_eq!(b.model_for_with(Some("lead"), &e), "base");
        assert_eq!(b.model_for_with(None, &e), "base");
        assert_eq!(
            b.roles_used(),
            [
                ("sub-ai".to_string(), "small".to_string()),
                ("lead".to_string(), "base".to_string())
            ]
        );
    }

    #[test]
    fn anthropic_wants_the_full_messages_url_and_a_caching_mode() {
        for (ep, bad) in [
            ("https://api.anthropic.com/v1/messages", false),
            ("http://127.0.0.1:9/v1/messages/", false),
            ("https://api.anthropic.com/v1/messages?x=1", false),
            ("https://api.anthropic.com", true),
            ("ftp://h/v1/messages", true),
            ("api.anthropic.com/v1/messages", true),
            ("http:///v1/messages", true),
        ] {
            assert_eq!(anthropic_endpoint_problem(ep).is_some(), bad, "{ep}");
        }
        let e = env_of(&[("FANTASTIC_AI_MODEL", "c"), ("ANTHROPIC_CACHING", "lots")]);
        assert!(backend_in("anthropic", &e, &dir())
            .unwrap_err()
            .to_string()
            .contains("not a caching mode"));
        let e = env_of(&[
            ("FANTASTIC_AI_MODEL", "c"),
            ("ANTHROPIC_PRICE_INPUT_PER_MTOK", "3"),
            ("ANTHROPIC_PRICE_OUTPUT_PER_MTOK", "15"),
        ]);
        let rec = backend_in("anthropic", &e, &dir())
            .unwrap()
            .record(None, &Map::new());
        assert_eq!(rec["caching"], "provider_cache");
        assert!(
            rec.get("max_tokens").is_none(),
            "no max_tokens unless MAX_TOKENS names one"
        );
        assert_eq!(rec["prices"], json!({"c": {"input": 3.0, "output": 15.0}}));
    }

    #[test]
    fn foundation_models_names_no_model_and_carries_its_system_block() {
        let b = backend_in("foundation_models", &env_of(&[]), &dir()).unwrap();
        let rec = b.record(Some("lead"), &Map::new());
        assert!(rec.get("model").is_none());
        assert!(rec["system_prompt"]
            .as_str()
            .is_some_and(|p| p.contains("call")));
        assert!(b.blockers_with(&env_of(&[])).is_empty());
    }

    /// the openai plug takes `temperature` and `top_p` from the sampling files, and only
    /// those: a vLLM knob there is not an OpenAI field
    #[test]
    fn the_openai_plug_takes_its_sampling_from_the_sampling_files() {
        let d = std::env::temp_dir().join(format!("e2e-openai-plug-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(
            d.join("sampling.json"),
            r#"{"temperature": 1.0, "top_p": 0.99, "repetition_penalty": 1.1}"#,
        )
        .unwrap();
        let e = env_of(&[
            ("FANTASTIC_AI_MODEL", "m"),
            ("OPENAI_ENDPOINT", "http://h:1/v1"),
        ]);
        let rec = backend_in("openai", &e, &d)
            .unwrap()
            .record(None, &Map::new());
        assert_eq!(
            (rec["temperature"].clone(), rec["top_p"].clone()),
            (json!(1.0), json!(0.99)),
            "{rec:?}"
        );
        assert!(rec.get("repetition_penalty").is_none(), "{rec:?}");
        assert_eq!(rec["handler_module"], json!("openai_backend.tools"));
        std::fs::remove_dir_all(&d).ok();
    }
}
