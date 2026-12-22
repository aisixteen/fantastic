//! THE `usage` VERB of a provider backend that keeps no ledger of its own (#192, #970):
//! each agent's token counts since its kernel started (RAM, a restart zeroes them), from
//! the usage each streamed reply reports, side calls included. The backend hands its
//! provider the agent's [`Counter`], counts a request once the server answers it
//! ([`Counter::request`]) and adds the reply's reported usage where it reads it, so a
//! request cut in mid-stream counts, with the tokens reported of it; the `usage` verb
//! ([`crate::declared::UsageVerb`]) answers [`reply`].
//!
//! The counts are priced (#970) at the record's `prices` for its `model`
//! ([`crate::prices`]): `cost_usd` and its breakdown. A reply that reports its cache
//! split (an OpenAI-wire `prompt_tokens_details`: `cache_write_tokens`, `cached_tokens`)
//! adds it ([`Counter::add_openai`]), priced at the record's cache prices.
//!
//! THE SHAPE is every backend's (Anthropic's own ledger answers the same): `requests`,
//! the [`crate::USAGE_KEYS`] totals, `prompt_tokens` (all three input kinds), `hit_rate`,
//! `by_model` (each model's `requests`, `input`, `cache_write`, `cache_read`, `output`,
//! `hit_rate`, priced or `unpriced`; a cache count no reply named, and its `hit_rate`, is
//! `null`) and `by_agent` (each calling chat's counts and cost).
//! A pass's counter is scoped to the pass's model and calling chat ([`Counter::for_pass`]). A split the record has
//! no cache prices for, and a reply with no split, price every prompt token at the input
//! price. A record that prices no model reports no cost;
//! one that prices others names this model in `unpriced_models`. Never $0 for an
//! unpriced model.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

use fantastic_kernel::{AgentId, Kernel};
use serde_json::{json, Map, Value};

use crate::prices::{cache_defaults_of, cost_of, Cost, PriceBook, Tally};

/// One bucket's counts.
#[derive(Default, Clone, Copy)]
struct Counts {
    requests: i64,
    /// Uncached input tokens.
    input: i64,
    /// The prompt tokens the provider wrote to its cache; `None`: no reply named them.
    write: Option<i64>,
    /// The prompt tokens the provider read from its cache; `None`: no reply named them.
    read: Option<i64>,
    output: i64,
}

impl Counts {
    fn bump(&mut self, c: Counts) {
        self.requests += c.requests;
        self.input += c.input;
        for (sum, n) in [(&mut self.write, c.write), (&mut self.read, c.read)] {
            *sum = n.map_or(*sum, |n| Some(sum.unwrap_or(0) + n));
        }
        self.output += c.output;
    }

    fn prompt(&self) -> i64 {
        self.input + self.write.unwrap_or(0) + self.read.unwrap_or(0)
    }

    /// The share of the prompt the cache served; `null`: no reply said.
    fn hit_rate(&self) -> Value {
        let p = self.prompt();
        match self.read {
            _ if p <= 0 => json!(0),
            Some(read) => json!(read as f64 / p as f64),
            None => Value::Null,
        }
    }

    /// The counts as `by_model` and `by_agent` show them.
    fn short(&self) -> Map<String, Value> {
        let v = json!({"requests": self.requests, "input": self.input, "cache_write": self.write,
                       "cache_read": self.read, "output": self.output, "hit_rate": self.hit_rate()});
        v.as_object().cloned().unwrap_or_default()
    }

    /// At `model`'s prices in `book` (the split, else every prompt token at the input
    /// price when the record has no cache rates); `None`: unpriced.
    fn cost(&self, book: &PriceBook, model: &str, backend: &str) -> Option<Cost> {
        let p = book.prices_for(model)?;
        let defaults = cache_defaults_of(backend);
        let split = Tally {
            input: self.input,
            write_5m: self.write.unwrap_or(0),
            read: self.read.unwrap_or(0),
            output: self.output,
            ..Tally::default()
        };
        let flat = Tally {
            input: self.prompt(),
            output: self.output,
            ..Tally::default()
        };
        cost_of(model, split, Tally::default(), &p, defaults)
            .or_else(|| cost_of(model, flat, Tally::default(), &p, defaults))
    }
}

/// One agent's ledger: the total, each model's, each calling chat's by model.
#[derive(Default)]
struct Ledger {
    total: Counts,
    by_model: BTreeMap<String, Counts>,
    by_agent: BTreeMap<String, BTreeMap<String, Counts>>,
}

/// One agent's running counts, handed to its provider for a pass ([`Counter::for_pass`]):
/// each answered request is counted with [`Counter::request`], its reply's reported usage
/// with [`Counter::add`] or [`Counter::add_openai`].
/// A default counter belongs to no agent (a test's).
#[derive(Clone, Default)]
pub struct Counter {
    ledger: Arc<Mutex<Ledger>>,
    /// The pass's model (none: the total and the caller's only).
    model: Option<String>,
    /// The calling chat.
    caller: Option<String>,
}

/// The chat that sent a `complete`: its `rid` is `<chat id>~<n>`.
#[must_use]
pub fn caller_of(rid: &str) -> Option<String> {
    let (chat, _) = rid.rsplit_once('~')?;
    (!chat.is_empty()).then(|| chat.to_string())
}

impl Counter {
    /// This counter for one pass: its counts also land on `model` and on `caller`.
    #[must_use]
    pub fn for_pass(&self, model: Option<&str>, caller: Option<String>) -> Counter {
        Counter {
            ledger: Arc::clone(&self.ledger),
            model: model.filter(|m| !m.is_empty()).map(str::to_string),
            caller,
        }
    }

    fn put(&self, c: Counts) {
        let mut l = self.ledger.lock().expect("usage poisoned");
        l.total.bump(c);
        let model = self.model.clone().unwrap_or_default();
        if self.model.is_some() {
            l.by_model.entry(model.clone()).or_default().bump(c);
        }
        if let Some(chat) = &self.caller {
            l.by_agent
                .entry(chat.clone())
                .or_default()
                .entry(model)
                .or_default()
                .bump(c);
        }
    }

    /// One request the server answered: its usage comes at the end of its stream, which a
    /// stop, a limit or a cut leaves unread.
    pub fn request(&self) {
        self.put(Counts {
            requests: 1,
            ..Counts::default()
        });
    }

    /// One reply's reported usage: its `prompt` and `output` tokens.
    pub fn add(&self, prompt: i64, output: i64) {
        self.put(Counts {
            input: prompt,
            output,
            ..Counts::default()
        });
    }

    /// One OpenAI-wire `usage` object: its `prompt_tokens` (the cache split in
    /// `prompt_tokens_details`: `cache_write_tokens`, `cached_tokens`) and its
    /// `completion_tokens`. A cache count the reply leaves out is unknown; any other counts 0.
    pub fn add_openai(&self, usage: &Value) {
        let n = |v: &Value| v.as_i64().unwrap_or(0);
        let d = &usage["prompt_tokens_details"];
        let (write, read) = (
            d["cache_write_tokens"].as_i64(),
            d["cached_tokens"].as_i64(),
        );
        self.put(Counts {
            input: n(&usage["prompt_tokens"]) - write.unwrap_or(0) - read.unwrap_or(0),
            write,
            read,
            output: n(&usage["completion_tokens"]),
            ..Counts::default()
        });
    }
}

/// Every agent's ledger on ONE kernel ([`Kernel::extension`]), keyed by agent id.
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

/// The agent's counts as the `usage` verb shows them (the module doc's shape), priced at
/// its record's `prices`. `backend` is the bundle's name: it picks the default cache
/// rates ([`cache_defaults_of`]).
#[must_use]
pub fn now(kernel: &Kernel, agent_id: &str, backend: &str) -> Value {
    let c = counter(kernel, agent_id);
    let l = c.ledger.lock().expect("usage poisoned");
    let [k_in, k_write, k_read, k_out] = crate::USAGE_KEYS;
    let mut out = Map::new();
    out.insert("requests".into(), json!(l.total.requests));
    out.insert(k_in.into(), json!(l.total.input));
    out.insert(k_write.into(), json!(l.total.write));
    out.insert(k_read.into(), json!(l.total.read));
    out.insert(k_out.into(), json!(l.total.output));
    out.insert("prompt_tokens".into(), json!(l.total.prompt()));
    out.insert("hit_rate".into(), l.total.hit_rate());
    let meta = crate::helpers::agent_meta(&AgentId::from(agent_id), kernel);
    let book = PriceBook::of(&meta);
    // counts no pass scoped to a model (a counter used outside `complete`) are the
    // record's own `model`'s
    let mut by_model = l.by_model.clone();
    let mut rest = l.total;
    for u in by_model.values() {
        rest.requests -= u.requests;
        rest.input -= u.input;
        rest.write = rest.write.map(|n| n - u.write.unwrap_or(0));
        rest.read = rest.read.map(|n| n - u.read.unwrap_or(0));
        rest.output -= u.output;
    }
    if rest.requests != 0 || rest.prompt() != 0 || rest.output != 0 {
        let model = meta
            .get("model")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        by_model.entry(model).or_default().bump(rest);
    }
    let priced = !book.is_empty();
    // the cost of a set of models, and the ones unpriced (never $0)
    let cost_of_models = |models: &BTreeMap<String, Counts>| {
        let (mut sum, mut any, mut unpriced) = (Cost::default(), false, Vec::new());
        for (m, u) in models {
            match u.cost(&book, m, backend) {
                Some(c) => {
                    sum = sum.plus(c);
                    any = true;
                }
                None => unpriced.push(m.clone()),
            }
        }
        (any.then_some(sum), unpriced)
    };
    if priced {
        let (sum, unpriced) = cost_of_models(&by_model);
        if let Some(cost) = sum {
            cost.priced_into(&mut out);
        }
        if !unpriced.is_empty() {
            out.insert("unpriced_models".into(), json!(unpriced));
        }
    }
    let models: Map<String, Value> = by_model
        .iter()
        .map(|(m, u)| {
            let mut v = u.short();
            if priced {
                match u.cost(&book, m, backend) {
                    Some(c) => c.priced_into(&mut v),
                    None => {
                        v.insert("unpriced".into(), json!(true));
                    }
                }
            }
            (m.clone(), Value::Object(v))
        })
        .collect();
    out.insert("by_model".into(), Value::Object(models));
    let agents: Map<String, Value> = l
        .by_agent
        .iter()
        .map(|(chat, models)| {
            let mut sum = Counts::default();
            models.values().for_each(|u| sum.bump(*u));
            let mut v = sum.short();
            if priced {
                let (cost, unpriced) = cost_of_models(models);
                if let Some(c) = cost {
                    c.priced_into(&mut v);
                }
                if !unpriced.is_empty() {
                    v.insert("unpriced_models".into(), json!(unpriced));
                }
            }
            (chat.clone(), Value::Object(v))
        })
        .collect();
    out.insert("by_agent".into(), Value::Object(agents));
    Value::Object(out)
}

/// The `usage` verb: the counts ([`now`]); `reset` returns them, then zeroes them.
#[must_use]
pub fn reply(kernel: &Kernel, agent_id: &str, backend: &str, reset: bool) -> Value {
    let out = now(kernel, agent_id, backend);
    if reset {
        *counter(kernel, agent_id)
            .ledger
            .lock()
            .expect("usage poisoned") = Ledger::default();
    }
    out
}

/// Forget the agent's counts (its delete): an id re-created later starts clean.
pub fn forget(kernel: &Kernel, agent_id: &str) {
    table(kernel)
        .0
        .lock()
        .expect("usage table poisoned")
        .remove(agent_id);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_caller_is_the_rid_prefix() {
        assert_eq!(caller_of("chat_ai~7").as_deref(), Some("chat_ai"));
        assert_eq!(caller_of("a~b~7").as_deref(), Some("a~b"));
        assert_eq!(caller_of("7"), None);
        assert_eq!(caller_of("~7"), None);
    }

    #[test]
    fn a_pass_counts_on_its_model_and_its_chat_and_the_parts_sum_to_the_total() {
        let kernel = Kernel::new();
        let c = counter(&kernel, "p");
        let u = json!({"prompt_tokens": 100, "completion_tokens": 7,
                       "prompt_tokens_details": {"cache_write_tokens": 20, "cached_tokens": 70}});
        for (model, chat) in [("m1", "lead"), ("m1", "w1"), ("m2", "w1")] {
            let pass = c.for_pass(Some(model), Some(chat.into()));
            pass.request();
            if model == "m1" {
                pass.add_openai(&u);
            } else {
                pass.add(50, 5);
            }
        }
        let v = now(&kernel, "p", "openai_backend");
        let [k_in, k_write, k_read, k_out] = crate::USAGE_KEYS;
        assert_eq!(
            (
                v["requests"].clone(),
                v[k_in].clone(),
                v[k_write].clone(),
                v[k_read].clone(),
                v[k_out].clone()
            ),
            (json!(3), json!(70), json!(40), json!(140), json!(19)),
            "{v}"
        );
        assert_eq!(v["prompt_tokens"], json!(250), "{v}");
        assert!(
            v.get("cached_tokens").is_none() && v.get("cost_usd").is_none(),
            "unpriced: no cost, {v}"
        );
        for (part, total) in [
            ("requests", "requests"),
            ("input", k_in),
            ("cache_write", k_write),
            ("cache_read", k_read),
            ("output", k_out),
        ] {
            for key in ["by_model", "by_agent"] {
                let sum: i64 = v[key]
                    .as_object()
                    .unwrap()
                    .values()
                    .map(|x| x[part].as_i64().unwrap_or(0))
                    .sum();
                assert_eq!(json!(sum), v[total], "{key} {part}: {v}");
            }
        }
        assert_eq!(v["by_model"]["m2"]["requests"], json!(1), "{v}");
        // m2's reply named no cache split: unknown, not a cache that served nothing
        for k in ["cache_write", "cache_read", "hit_rate"] {
            assert_eq!(v["by_model"]["m2"][k], Value::Null, "{k}: {v}");
        }
        assert_eq!(v["by_agent"]["w1"]["requests"], json!(2), "{v}");
    }

    #[test]
    fn a_reset_zeroes_the_breakdowns_too() {
        let kernel = Kernel::new();
        let c = counter(&kernel, "p").for_pass(Some("m"), Some("c".into()));
        c.request();
        c.add(1, 1);
        assert_eq!(reply(&kernel, "p", "x", true)["requests"], json!(1));
        let v = now(&kernel, "p", "x");
        assert_eq!(v["requests"], json!(0));
        assert!(
            v["by_model"].as_object().unwrap().is_empty()
                && v["by_agent"].as_object().unwrap().is_empty(),
            "{v}"
        );
    }
}
