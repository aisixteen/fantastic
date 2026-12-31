//! THE `usage` VERB of a provider backend that keeps no ledger of its own (#192, #970):
//! each agent's token counts since it was created, and since its kernel started
//! (`usage_since_boot`), from the usage each streamed reply reports, side calls included.
//! The counts persist (#1321): the running total is kept in the agent's usage file
//! ([`crate::usage_file`]), read once when the agent's counts are first asked for, so a
//! restart keeps them; an agent with no directory keeps them in RAM. The backend hands its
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
//! A pass's counter is scoped to the pass's model and calling chat ([`Counter::for_pass`]). The
//! tokens of a cache count the record has no price for, and every prompt token of a reply with
//! no split, cost the input price, as on the chat's rows ([`crate::prices::price`]). A record
//! that prices no model reports no cost;
//! one that prices others names this model in `unpriced_models`. Never $0 for an
//! unpriced model.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

use fantastic_kernel::{AgentId, Kernel};
use serde_json::{json, Map, Value};

use crate::prices::{cache_defaults_of, price, Cost, PriceBook, Tally};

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

    /// `self`'s counts plus `o`'s.
    fn plus(mut self, o: Counts) -> Counts {
        self.bump(o);
        self
    }

    /// The counts as the usage file holds them: a cache count no reply named is left out.
    fn to_json(self) -> Map<String, Value> {
        let mut m = Map::new();
        m.insert("requests".into(), json!(self.requests));
        m.insert("input".into(), json!(self.input));
        for (key, n) in [("cache_write", self.write), ("cache_read", self.read)] {
            if let Some(n) = n {
                m.insert(key.into(), json!(n));
            }
        }
        m.insert("output".into(), json!(self.output));
        m
    }

    /// The counts a usage file holds: a cache count it leaves out is unknown, any other 0.
    fn from_json(v: &Value) -> Counts {
        let n = |key: &str| v.get(key).and_then(Value::as_i64);
        Counts {
            requests: n("requests").unwrap_or(0),
            input: n("input").unwrap_or(0),
            write: n("cache_write"),
            read: n("cache_read"),
            output: n("output").unwrap_or(0),
        }
    }

    /// The counts as `by_model` and `by_agent` show them.
    fn short(&self) -> Map<String, Value> {
        let v = json!({"requests": self.requests, "input": self.input, "cache_write": self.write,
                       "cache_read": self.read, "output": self.output, "hit_rate": self.hit_rate()});
        v.as_object().cloned().unwrap_or_default()
    }

    /// At `model`'s prices in `book`, by the chat's own rule ([`price`]); `None`: unpriced.
    fn cost(&self, book: &PriceBook, model: &str, backend: &str) -> Option<Cost> {
        let p = book.prices_for(model)?;
        let counts = Tally {
            input: self.input,
            write_5m: self.write.unwrap_or(0),
            read: self.read.unwrap_or(0),
            output: self.output,
            ..Tally::default()
        };
        price(
            model,
            counts,
            Tally::default(),
            &p,
            cache_defaults_of(backend),
        )
    }
}

/// One agent's ledger: the total, each model's, each calling chat's by model.
#[derive(Default)]
struct Ledger {
    total: Counts,
    by_model: BTreeMap<String, Counts>,
    by_agent: BTreeMap<String, BTreeMap<String, Counts>>,
}

impl Ledger {
    /// `self`'s counts plus `o`'s.
    fn plus(&self, o: &Ledger) -> Ledger {
        let mut out = Ledger {
            total: self.total.plus(o.total),
            by_model: self.by_model.clone(),
            by_agent: self.by_agent.clone(),
        };
        for (m, c) in &o.by_model {
            out.by_model.entry(m.clone()).or_default().bump(*c);
        }
        for (chat, models) in &o.by_agent {
            let mine = out.by_agent.entry(chat.clone()).or_default();
            for (m, c) in models {
                mine.entry(m.clone()).or_default().bump(*c);
            }
        }
        out
    }

    /// The usage file's form ([`crate::usage_file`]): the total's counts, `by_model`, and
    /// `by_agent` (each chat's counts, with its own `by_model`).
    fn to_json(&self) -> Value {
        let models = |models: &BTreeMap<String, Counts>| -> Value {
            Value::Object(
                models
                    .iter()
                    .map(|(m, c)| (m.clone(), Value::Object(c.to_json())))
                    .collect(),
            )
        };
        let mut out = self.total.to_json();
        out.insert("by_model".into(), models(&self.by_model));
        let agents: Map<String, Value> = self
            .by_agent
            .iter()
            .map(|(chat, of)| {
                let mut sum = Counts::default();
                of.values().for_each(|c| sum.bump(*c));
                let mut v = sum.to_json();
                v.insert("by_model".into(), models(of));
                (chat.clone(), Value::Object(v))
            })
            .collect();
        out.insert("by_agent".into(), Value::Object(agents));
        Value::Object(out)
    }

    /// The counts a usage file holds ([`Ledger::to_json`]).
    fn from_json(v: &Value) -> Ledger {
        let models = |v: &Value| -> BTreeMap<String, Counts> {
            v.get("by_model")
                .and_then(Value::as_object)
                .map(|m| {
                    m.iter()
                        .map(|(k, c)| (k.clone(), Counts::from_json(c)))
                        .collect()
                })
                .unwrap_or_default()
        };
        Ledger {
            total: Counts::from_json(v),
            by_model: models(v),
            by_agent: v
                .get("by_agent")
                .and_then(Value::as_object)
                .map(|m| {
                    m.iter()
                        .map(|(chat, c)| (chat.clone(), models(c)))
                        .collect()
                })
                .unwrap_or_default(),
        }
    }
}

/// What an agent's counts keep across restarts: the counts from before this kernel (its
/// usage file, read once) and the file the running total is written to.
struct Kept {
    base: Mutex<Ledger>,
    file: Arc<crate::usage_file::Sidecar>,
}

/// One agent's running counts, handed to its provider for a pass ([`Counter::for_pass`]):
/// each answered request is counted with [`Counter::request`], its reply's reported usage
/// with [`Counter::add`] or [`Counter::add_openai`].
/// A default counter belongs to no agent (a test's).
#[derive(Clone, Default)]
pub struct Counter {
    /// The counts since this kernel started.
    ledger: Arc<Mutex<Ledger>>,
    /// The counts from before it and their file; none for an agent with no directory.
    kept: Option<Arc<Kept>>,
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
            kept: self.kept.clone(),
            model: model.filter(|m| !m.is_empty()).map(str::to_string),
            caller,
        }
    }

    fn put(&self, c: Counts) {
        {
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
        // the running total is due in the agent's file: its one writer takes it
        if let Some(kept) = &self.kept {
            let (kept2, boot) = (Arc::clone(kept), Arc::clone(&self.ledger));
            kept.file.changed(move || life(&kept2, &boot).to_json());
        }
    }

    /// The counts since the agent was created: what its file held plus this kernel's.
    fn lifetime(&self) -> Ledger {
        match &self.kept {
            Some(kept) => life(kept, &self.ledger),
            None => self
                .ledger
                .lock()
                .expect("usage poisoned")
                .plus(&Ledger::default()),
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

/// The base plus the counts since this kernel started (the base is locked first, here and
/// wherever both are held).
fn life(kept: &Kept, boot: &Mutex<Ledger>) -> Ledger {
    let base = kept.base.lock().expect("usage base poisoned");
    let boot = boot.lock().expect("usage poisoned");
    base.plus(&boot)
}

/// Every agent's ledger on ONE kernel ([`Kernel::extension`]), keyed by agent id.
#[derive(Default)]
struct Table(Mutex<HashMap<String, Counter>>);

fn table(kernel: &Kernel) -> Arc<Table> {
    kernel.extension::<Table>("provider.usage")
}

/// The agent's counter — created on first use, when its usage file is read: what it
/// holds is the base this kernel's counts add to.
#[must_use]
pub fn counter(kernel: &Kernel, agent_id: &str) -> Counter {
    let t = table(kernel);
    let known = |c: Option<Counter>| {
        let mut map = t.0.lock().expect("usage table poisoned");
        match c {
            Some(c) => Some(map.entry(agent_id.to_string()).or_insert(c).clone()),
            None => map.get(agent_id).cloned(),
        }
    };
    if let Some(c) = known(None) {
        return c;
    }
    // read with no lock held: a disk that does not answer keeps no other agent's counts
    let file = crate::usage_file::Sidecar::of(&AgentId::from(agent_id), kernel);
    let fresh = Counter {
        kept: file.map(|file| {
            let base = file
                .read()
                .map_or_else(Ledger::default, |v| Ledger::from_json(&v));
            Arc::new(Kept {
                base: Mutex::new(base),
                file,
            })
        }),
        ..Counter::default()
    };
    known(Some(fresh)).expect("just put")
}

/// `work` on the counts of `agent_id` off the threads the agents share: the first look at
/// them reads the usage file, a reset, a stop and a delete write it.
pub async fn off<T: Send + 'static>(
    kernel: &Arc<Kernel>,
    agent_id: &AgentId,
    work: impl FnOnce(&Kernel, &str) -> T + Send + 'static,
) -> T {
    let (k, id) = (Arc::clone(kernel), agent_id.clone());
    fantastic_fs::off(move || work(&k, id.as_str())).await
}

/// The agent's counts as the `usage` verb shows them (the module doc's shape), priced at
/// its record's `prices`. `backend` is the bundle's name: it picks the default cache
/// rates ([`cache_defaults_of`]).
#[must_use]
pub fn now(kernel: &Kernel, agent_id: &str, backend: &str) -> Value {
    let c = counter(kernel, agent_id);
    let meta = crate::helpers::agent_meta(&AgentId::from(agent_id), kernel);
    let mut out = shown(&c.lifetime(), &meta, backend);
    let boot = shown(&c.ledger.lock().expect("usage poisoned"), &meta, backend);
    out.insert("usage_since_boot".into(), Value::Object(boot));
    // counts the file does not hold (it could not be read, or its last write failed)
    if let Some(e) = c.kept.as_ref().and_then(|k| k.file.error()) {
        out.insert("usage_log_error".into(), json!(e));
    }
    Value::Object(out)
}

/// The counts of `l` in the `usage` shape (the module doc's), priced at `meta`'s `prices`.
fn shown(l: &Ledger, meta: &Map<String, Value>, backend: &str) -> Map<String, Value> {
    let [k_in, k_write, k_read, k_out] = crate::USAGE_KEYS;
    let mut out = Map::new();
    out.insert("requests".into(), json!(l.total.requests));
    out.insert(k_in.into(), json!(l.total.input));
    out.insert(k_write.into(), json!(l.total.write));
    out.insert(k_read.into(), json!(l.total.read));
    out.insert(k_out.into(), json!(l.total.output));
    out.insert("prompt_tokens".into(), json!(l.total.prompt()));
    out.insert("hit_rate".into(), l.total.hit_rate());
    let book = PriceBook::of(meta);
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
    out
}

/// The `usage` verb: the counts ([`now`]); `reset` returns them, then zeroes them, the
/// ones the agent's file holds too.
#[must_use]
pub fn reply(kernel: &Kernel, agent_id: &str, backend: &str, reset: bool) -> Value {
    let out = now(kernel, agent_id, backend);
    if reset {
        let c = counter(kernel, agent_id);
        match &c.kept {
            Some(kept) => {
                {
                    let mut base = kept.base.lock().expect("usage base poisoned");
                    *base = Ledger::default();
                    *c.ledger.lock().expect("usage poisoned") = Ledger::default();
                }
                kept.file.flush(&Ledger::default().to_json());
            }
            None => *c.ledger.lock().expect("usage poisoned") = Ledger::default(),
        }
    }
    out
}

/// A GRACEFUL STOP: the agent's running total is written now, whatever its writer still
/// owes. An agent whose counts were never asked for has nothing to write.
pub fn flush(kernel: &Kernel, agent_id: &str) {
    let known = table(kernel)
        .0
        .lock()
        .expect("usage table poisoned")
        .get(agent_id)
        .cloned();
    if let Some((c, kept)) = known.and_then(|c| c.kept.clone().map(|k| (c, k))) {
        kept.file.flush(&life(&kept, &c.ledger).to_json());
    }
}

/// Forget the agent's counts (its delete), its usage file with them: an id re-created
/// later starts clean.
pub fn forget(kernel: &Kernel, agent_id: &str) {
    table(kernel)
        .0
        .lock()
        .expect("usage table poisoned")
        .remove(agent_id);
    crate::usage_file::Sidecar::forget(&AgentId::from(agent_id), kernel);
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

    /// THE SAME REQUEST COSTS THE SAME in the provider's `usage` and on the chat's row (#1321),
    /// whatever cache prices the entry names, and the chat's passes sum to the ledger's cost.
    #[test]
    fn a_request_costs_the_same_in_the_usage_and_in_the_chat() {
        let report = |prompt: i64, write: i64, read: i64, output: i64| {
            json!({"prompt_tokens": prompt, "completion_tokens": output,
                   "prompt_tokens_details": {"cache_write_tokens": write, "cached_tokens": read}})
        };
        // one request reads the cache, one writes it, one does both
        let requests = [
            report(1000, 0, 600, 50),
            report(1000, 300, 0, 50),
            report(1000, 200, 700, 50),
        ];
        // each entry, and by hand the USD per million of the three requests at it
        for (entry, want) in [
            // no cache price: 1000 * 3 + 50 * 15 each
            (
                json!({"input": 3.0, "output": 15.0}),
                [3750.0, 3750.0, 3750.0],
            ),
            // a read price alone: the reads at 0.3, the writes at the input price
            (
                json!({"input": 3.0, "output": 15.0, "cache_read": 0.3}),
                [2130.0, 3750.0, 1860.0],
            ),
            // a write price alone: the writes at 3.75, the reads at the input price
            (
                json!({"input": 3.0, "output": 15.0, "cache_write_5m": 3.75}),
                [3750.0, 3975.0, 3900.0],
            ),
            // both
            (
                json!({"input": 3.0, "output": 15.0, "cache_read": 0.3, "cache_write_5m": 3.75}),
                [2130.0, 3975.0, 2010.0],
            ),
        ] {
            let record = json!({"model": "m", "prices": {"m": entry}});
            let meta = record.as_object().unwrap();
            // the cost the chat puts on the row of a pass of this one request
            let on_the_row = |usage: &Value| {
                let cell = crate::provider::ReportCell::default();
                crate::think::note_openai_usage(&json!({"usage": usage}), &cell);
                let counts = crate::used::Counts::of(&cell.lock().unwrap());
                match crate::row_attrs::cost(counts.as_ref(), meta, "m", None) {
                    Some(crate::row_attrs::PassCost::Priced { cost, .. }) => cost,
                    other => panic!("{usage} at {record}: {other:?}"),
                }
            };
            let near = |got: f64, want: f64, what: &str| {
                assert!(
                    (got - want).abs() < 1e-12,
                    "{what} at {record}: {got}, not {want}"
                );
            };
            let (all, mut sum) = (Counter::default(), 0.0);
            for (usage, want) in requests.iter().zip(want) {
                let one = Counter::default();
                for c in [&one, &all] {
                    c.for_pass(Some("m"), None).add_openai(usage);
                }
                let v = shown(&one.lifetime(), meta, "openai_backend");
                near(v["cost_usd"].as_f64().unwrap(), want / 1e6, "the usage");
                near(on_the_row(usage).total(), want / 1e6, "the chat");
                sum += want / 1e6;
            }
            let v = shown(&all.lifetime(), meta, "openai_backend");
            near(v["cost_usd"].as_f64().unwrap(), sum, "the three");
        }
    }

    // ─── the usage file (#1321) ─────────────────────────────────────────────────────

    /// A kernel whose agent `p` has `dir` as its own directory: a process over the record.
    fn kernel_at(dir: &std::path::Path) -> Arc<Kernel> {
        let k = Arc::new(Kernel::new());
        let a = fantastic_kernel::Agent::new(
            AgentId::from("p"),
            None,
            None,
            Map::new(),
            dir.to_path_buf(),
            false,
        );
        fantastic_kernel::test_support::register(&k, a);
        k
    }

    /// Until every change of `p`'s counts so far is in its file.
    async fn written(k: &Kernel) {
        crate::usage_file::Sidecar::of(&AgentId::from("p"), k)
            .expect("p has a directory")
            .written()
            .await;
    }

    fn file_of(dir: &std::path::Path) -> Value {
        let text = std::fs::read_to_string(dir.join(crate::usage_file::FILE)).expect("the file");
        serde_json::from_str(&text).expect("json")
    }

    const SPLIT: &str = r#"{"prompt_tokens": 100, "completion_tokens": 7,
        "prompt_tokens_details": {"cache_write_tokens": 20, "cached_tokens": 70}}"#;

    /// A restart keeps the counts: the next process shows the lifetime total, by model and
    /// by chat, and its own counts apart as `usage_since_boot`.
    #[tokio::test]
    async fn a_restart_keeps_the_counts_and_shows_its_own_apart() {
        let tmp = tempfile::TempDir::new().unwrap();
        let [k_in, k_write, k_read, k_out] = crate::USAGE_KEYS;
        {
            let k = kernel_at(tmp.path());
            let pass = counter(&k, "p").for_pass(Some("m1"), Some("lead".into()));
            pass.request();
            pass.add_openai(&serde_json::from_str(SPLIT).unwrap());
            written(&k).await;
        }
        let k = kernel_at(tmp.path());
        let v = now(&k, "p", "openai_backend");
        assert_eq!(
            (
                v["requests"].clone(),
                v[k_in].clone(),
                v[k_write].clone(),
                v[k_read].clone(),
                v[k_out].clone()
            ),
            (json!(1), json!(10), json!(20), json!(70), json!(7)),
            "{v}"
        );
        assert_eq!(v["by_model"]["m1"]["cache_read"], json!(70), "{v}");
        assert_eq!(v["by_agent"]["lead"]["requests"], json!(1), "{v}");
        assert_eq!(v["usage_since_boot"]["requests"], json!(0), "{v}");
        assert!(v.get("usage_log_error").is_none(), "{v}");
        // this process's own request adds to both
        let pass = counter(&k, "p").for_pass(Some("m1"), Some("w1".into()));
        pass.request();
        pass.add(50, 5);
        let v = now(&k, "p", "openai_backend");
        assert_eq!(v["requests"], json!(2), "{v}");
        assert_eq!(v[k_out], json!(12), "{v}");
        assert_eq!(v["usage_since_boot"]["requests"], json!(1), "{v}");
        assert_eq!(v["usage_since_boot"][k_out], json!(5), "{v}");
        assert_eq!(v["by_agent"]["w1"]["output"], json!(5), "{v}");
        written(&k).await;
        assert_eq!(file_of(tmp.path())["requests"], json!(2));
    }

    /// A cache count no reply named stays unknown across a restart: left out of the file,
    /// `null` in the reply, never 0.
    #[tokio::test]
    async fn an_unreported_cache_count_stays_unknown_after_a_restart() {
        let tmp = tempfile::TempDir::new().unwrap();
        {
            let k = kernel_at(tmp.path());
            let pass = counter(&k, "p").for_pass(Some("m2"), Some("w1".into()));
            pass.request();
            pass.add(50, 5);
            written(&k).await;
        }
        let file = file_of(tmp.path());
        assert_eq!(file["input"], json!(50), "{file}");
        for at in [&file, &file["by_model"]["m2"], &file["by_agent"]["w1"]] {
            assert!(
                at.get("cache_read").is_none() && at.get("cache_write").is_none(),
                "{file}"
            );
        }
        let k = kernel_at(tmp.path());
        let v = now(&k, "p", "openai_backend");
        let [_, k_write, k_read, _] = crate::USAGE_KEYS;
        assert_eq!(v["prompt_tokens"], json!(50), "{v}");
        for k in [k_write, k_read, "hit_rate"] {
            assert_eq!(v[k], Value::Null, "{k}: {v}");
        }
        for k in ["cache_write", "cache_read", "hit_rate"] {
            assert_eq!(v["by_model"]["m2"][k], Value::Null, "{k}: {v}");
            assert_eq!(v["by_agent"]["w1"][k], Value::Null, "{k}: {v}");
        }
    }

    /// Requests that end at the same moment all land in the file: one writer, the newest
    /// total, and no temp file left behind.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn answers_that_end_together_all_reach_the_file() {
        let tmp = tempfile::TempDir::new().unwrap();
        let k = kernel_at(tmp.path());
        let ends = (0..8).map(|i| {
            let pass = counter(&k, "p").for_pass(Some("m"), Some(format!("w{i}")));
            tokio::spawn(async move {
                for _ in 0..50 {
                    pass.request();
                    pass.add(3, 1);
                    tokio::task::yield_now().await;
                }
            })
        });
        for end in ends.collect::<Vec<_>>() {
            end.await.unwrap();
        }
        written(&k).await;
        let file = file_of(tmp.path());
        assert_eq!(
            (
                file["requests"].clone(),
                file["input"].clone(),
                file["output"].clone()
            ),
            (json!(400), json!(1200), json!(400)),
            "{file}"
        );
        assert_eq!(file["by_agent"].as_object().unwrap().len(), 8, "{file}");
        let names: Vec<String> = std::fs::read_dir(tmp.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec![crate::usage_file::FILE.to_string()]);
    }

    /// `reset` zeroes the saved totals too: the next process starts from zero.
    #[tokio::test]
    async fn a_reset_zeroes_the_file_too() {
        let tmp = tempfile::TempDir::new().unwrap();
        {
            let k = kernel_at(tmp.path());
            let pass = counter(&k, "p").for_pass(Some("m"), Some("c".into()));
            pass.request();
            pass.add(4, 2);
            written(&k).await;
        }
        let k = kernel_at(tmp.path());
        let pass = counter(&k, "p").for_pass(Some("m"), Some("c".into()));
        pass.request();
        written(&k).await;
        assert_eq!(reply(&k, "p", "x", true)["requests"], json!(2));
        assert_eq!(now(&k, "p", "x")["requests"], json!(0));
        let file = file_of(tmp.path());
        assert_eq!(file["requests"], json!(0), "{file}");
        assert!(file["by_agent"].as_object().unwrap().is_empty(), "{file}");
        let next = kernel_at(tmp.path());
        let v = now(&next, "p", "x");
        assert_eq!(v["requests"], json!(0), "{v}");
        assert!(v["by_model"].as_object().unwrap().is_empty(), "{v}");
    }

    /// A file that cannot be read is an error the reply names, and it is never written
    /// over: not by a request, not by a reset, not by a graceful stop.
    #[tokio::test]
    async fn an_unreadable_file_is_an_error_and_is_never_overwritten() {
        for broken in ["{\"requests\": 7", "[1, 2]", ""] {
            let tmp = tempfile::TempDir::new().unwrap();
            let path = tmp.path().join(crate::usage_file::FILE);
            std::fs::write(&path, broken).unwrap();
            let k = kernel_at(tmp.path());
            let pass = counter(&k, "p").for_pass(Some("m"), Some("c".into()));
            pass.request();
            pass.add(4, 2);
            written(&k).await;
            let v = now(&k, "p", "x");
            let e = v["usage_log_error"].as_str().unwrap_or_default();
            assert!(e.contains(crate::usage_file::FILE), "{broken:?}: {v}");
            // this process's own counts are still shown
            assert_eq!(v["usage_since_boot"]["requests"], json!(1), "{v}");
            let _ = reply(&k, "p", "x", true);
            flush(&k, "p");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), broken);
        }
    }

    /// A graceful stop writes what the writer still owes.
    #[tokio::test]
    async fn a_graceful_stop_writes_what_is_due() {
        let tmp = tempfile::TempDir::new().unwrap();
        let k = kernel_at(tmp.path());
        let pass = counter(&k, "p").for_pass(Some("m"), Some("c".into()));
        pass.request();
        pass.add(4, 2);
        // the writer's task has not run yet on this one thread
        assert!(!tmp.path().join(crate::usage_file::FILE).exists());
        flush(&k, "p");
        assert_eq!(file_of(tmp.path())["output"], json!(2));
    }

    /// A deleted agent's file goes with it: the id created again starts clean.
    #[tokio::test]
    async fn a_deleted_agents_file_goes_with_it() {
        let tmp = tempfile::TempDir::new().unwrap();
        let k = kernel_at(tmp.path());
        counter(&k, "p").request();
        written(&k).await;
        forget(&k, "p");
        assert!(!tmp.path().join(crate::usage_file::FILE).exists());
        assert_eq!(now(&k, "p", "x")["requests"], json!(0));
    }
}
