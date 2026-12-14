//! THE `usage` VERB of a provider backend that keeps no ledger of its own (#192, #970):
//! each agent's token counts since its kernel started (RAM, a restart zeroes them), from
//! the usage each streamed reply reports, side calls included. The backend hands its
//! provider the agent's [`Counter`] and adds each reply's reported usage to it where it
//! reads that usage; the `usage` verb ([`crate::declared::UsageVerb`]) answers
//! [`reply`].
//!
//! The counts are priced (#970) at the record's `prices` for its `model`
//! ([`crate::prices`]): `cost_usd` and its breakdown. A reply that reports its cache
//! split (an OpenAI-wire `prompt_tokens_details`: `cache_write_tokens`, `cached_tokens`)
//! adds it ([`Counter::add_openai`]); the verb then shows `cache_write_tokens` and
//! `cached_tokens`, and prices them at the record's cache prices. A split the record has
//! no cache prices for, and a reply with no split, price every prompt token at the input
//! price. A record that prices no model reports no cost;
//! one that prices others names this model in `unpriced_models`. Never $0 for an
//! unpriced model.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use fantastic_kernel::{AgentId, Kernel};
use serde_json::{json, Value};

use crate::prices::{cache_defaults_of, cost_of, PriceBook, Tally};

/// One agent's counts.
#[derive(Default, Clone, Copy)]
struct Counts {
    requests: i64,
    /// Every prompt token: uncached, cache write and cache read.
    prompt: i64,
    /// The prompt tokens the provider wrote to its cache.
    write: i64,
    /// The prompt tokens the provider read from its cache.
    read: i64,
    output: i64,
}

/// One agent's running counts, handed to its provider: each reply's reported usage is
/// added with [`Counter::add`]. A default counter belongs to no agent (a test's).
#[derive(Clone, Default)]
pub struct Counter(Arc<Mutex<Counts>>);

impl Counter {
    /// One reply's reported usage: one request, its `prompt` and `output` tokens.
    pub fn add(&self, prompt: i64, output: i64) {
        let mut c = self.0.lock().expect("usage poisoned");
        c.requests += 1;
        c.prompt += prompt;
        c.output += output;
    }

    /// One OpenAI-wire `usage` object: one request, its `prompt_tokens` (the cache split in
    /// `prompt_tokens_details`: `cache_write_tokens`, `cached_tokens`) and its
    /// `completion_tokens`. A field the reply leaves out counts 0.
    pub fn add_openai(&self, usage: &Value) {
        let n = |v: &Value| v.as_i64().unwrap_or(0);
        let d = &usage["prompt_tokens_details"];
        let mut c = self.0.lock().expect("usage poisoned");
        c.requests += 1;
        c.prompt += n(&usage["prompt_tokens"]);
        c.write += n(&d["cache_write_tokens"]);
        c.read += n(&d["cached_tokens"]);
        c.output += n(&usage["completion_tokens"]);
    }

    fn get(&self) -> Counts {
        *self.0.lock().expect("usage poisoned")
    }
}

/// Every agent's counter on ONE kernel ([`Kernel::extension`]), keyed by agent id.
#[derive(Default)]
struct Table(Mutex<HashMap<String, Counter>>);

fn table(kernel: &Kernel) -> Arc<Table> {
    kernel.extension::<Table>("provider.usage")
}

/// The agent's counter — created on first use.
#[must_use]
pub fn counter(kernel: &Kernel, agent_id: &str) -> Counter {
    let t = table(kernel);
    let mut map = t.0.lock().expect("usage table poisoned");
    map.entry(agent_id.to_string()).or_default().clone()
}

/// The agent's counts, zero when it has none.
fn counts(kernel: &Kernel, agent_id: &str) -> Counts {
    let t = table(kernel);
    let map = t.0.lock().expect("usage table poisoned");
    map.get(agent_id).map(Counter::get).unwrap_or_default()
}

/// The agent's counts as the `usage` verb shows them, priced at its record's `prices`
/// for its `model` (see the module doc). `backend` is the bundle's name: it picks the
/// default cache rates ([`cache_defaults_of`]).
#[must_use]
pub fn now(kernel: &Kernel, agent_id: &str, backend: &str) -> Value {
    let u = counts(kernel, agent_id);
    let mut out = json!({"requests": u.requests, "prompt_tokens": u.prompt, "output_tokens": u.output});
    if u.write != 0 || u.read != 0 {
        if let Some(m) = out.as_object_mut() {
            m.insert("cache_write_tokens".into(), json!(u.write));
            m.insert("cached_tokens".into(), json!(u.read));
        }
    }
    let meta = crate::helpers::agent_meta(&AgentId::from(agent_id), kernel);
    let book = PriceBook::of(&meta);
    if book.is_empty() {
        return out;
    }
    let model = meta.get("model").and_then(Value::as_str).unwrap_or_default();
    let split = Tally {
        input: u.prompt - u.write - u.read,
        write_5m: u.write,
        read: u.read,
        output: u.output,
        ..Tally::default()
    };
    let flat = Tally {
        input: u.prompt,
        output: u.output,
        ..Tally::default()
    };
    let cost = book.prices_for(model).and_then(|p| {
        let defaults = cache_defaults_of(backend);
        cost_of(model, split, Tally::default(), &p, defaults)
            .or_else(|| cost_of(model, flat, Tally::default(), &p, defaults))
    });
    if let Some(m) = out.as_object_mut() {
        match cost {
            Some(c) => c.priced_into(m),
            None => {
                m.insert("unpriced_models".into(), json!([model]));
            }
        }
    }
    out
}

/// The `usage` verb: the counts ([`now`]); `reset` returns them, then zeroes them.
#[must_use]
pub fn reply(kernel: &Kernel, agent_id: &str, backend: &str, reset: bool) -> Value {
    let out = now(kernel, agent_id, backend);
    if reset {
        *counter(kernel, agent_id).0.lock().expect("usage poisoned") = Counts::default();
    }
    out
}

/// Forget the agent's counts (its delete): an id re-created later starts clean.
pub fn forget(kernel: &Kernel, agent_id: &str) {
    table(kernel).0.lock().expect("usage table poisoned").remove(agent_id);
}
