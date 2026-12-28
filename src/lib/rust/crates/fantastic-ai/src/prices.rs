//! PRICES (#970): the one reading of a provider record's `prices` and the one computation
//! of what token counts cost, shared by every backend's `usage` reply and by the chat's
//! per-pass `cost` attribute.
//!
//! A record's `prices` is `{<model>: {input, output, cache_read?, cache_write_5m?}}`, USD
//! per million tokens ([`crate::record::ModelPrice`]). A model is priced by its own entry,
//! else by the entry of the id it is a dated form of (`<id>-<suffix>`, the longest such
//! id). A model with no entry is unpriced: no cost is reported for it, never $0.
//!
//! The anthropic record also carries `price_input_long_per_mtok`,
//! `price_output_long_per_mtok` and `price_cache_write_1h_per_mtok`; [`PriceBook::of`]
//! reads them from any record that has them.
//!
//! A cache price the entry leaves unset is the provider's default rate when its bundle
//! has one ([`cache_defaults_of`]: only `anthropic_backend`); with none, the tokens that need
//! it cost the input price ([`price`], the one rule of the `usage` reply and of the chat).

use std::collections::BTreeMap;

use serde_json::{json, Map, Value};

/// One model's prices, USD per million tokens; `None` = unset. The base input and output
/// prices price the base bucket, the `_long` ones the long-context bucket (unset, the
/// base). The cache prices are optional (see [`bucket_cost`]).
#[derive(Default, Clone, Copy, Debug, PartialEq)]
pub struct Prices {
    /// Per million uncached input tokens.
    pub input: Option<f64>,
    /// Per million output tokens.
    pub output: Option<f64>,
    /// Per million uncached input tokens of a long-context request.
    pub input_long: Option<f64>,
    /// Per million output tokens of a long-context request.
    pub output_long: Option<f64>,
    /// Per million cache-read input tokens.
    pub cache_read: Option<f64>,
    /// Per million 5-minute cache-write input tokens.
    pub cache_write_5m: Option<f64>,
    /// Per million 1-hour cache-write input tokens.
    pub cache_write_1h: Option<f64>,
}

/// The three cache rates of one bucket, USD per million tokens.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CacheRates {
    /// A cache read.
    pub read: f64,
    /// A 5-minute cache write.
    pub write_5m: f64,
    /// A 1-hour cache write.
    pub write_1h: f64,
}

/// A provider's default cache rates for `model` at the input price `price_in`.
pub type CacheDefaults = fn(&str, f64) -> CacheRates;

/// Anthropic's default cache rates of `model` at the input price `price_in`: a 5-minute
/// write 1.25x, a 1-hour write 2x, a read 0.1x; Sonnet 5.5 and Opus 5.5 read at 0.05x. A
/// model matches by its id or a dated form of it (`claude-sonnet-5-5-<date>`).
#[must_use]
pub fn anthropic_cache_rates(model: &str, price_in: f64) -> CacheRates {
    const CHEAP_READ: [&str; 2] = ["claude-sonnet-5-5", "claude-opus-5-5"];
    let cheap_read = CHEAP_READ.iter().any(|id| dated_form(model, id));
    CacheRates {
        read: price_in * if cheap_read { 0.05 } else { 0.1 },
        write_5m: price_in * 1.25,
        write_1h: price_in * 2.0,
    }
}

/// The default cache rates of the provider bundle `handler_module`: `anthropic_backend`
/// has Anthropic's ([`anthropic_cache_rates`]); every other bundle has none.
#[must_use]
pub fn cache_defaults_of(handler_module: &str) -> Option<CacheDefaults> {
    match handler_module {
        "anthropic_backend" => Some(anthropic_cache_rates),
        _ => None,
    }
}

/// `model` is `id` or a dated form of it (`<id>-<suffix>`).
#[must_use]
pub fn dated_form(model: &str, id: &str) -> bool {
    model == id
        || model
            .strip_prefix(id)
            .is_some_and(|rest| rest.starts_with('-'))
}

/// The id among `ids` that prices `model`: `model` itself, else the longest id `model`
/// is a dated form of.
pub(crate) fn match_id<'a>(
    ids: impl Iterator<Item = &'a String>,
    model: &str,
) -> Option<&'a String> {
    let mut best: Option<&String> = None;
    for id in ids {
        if id == model {
            return Some(id);
        }
        if dated_form(model, id) && best.is_none_or(|b| id.len() > b.len()) {
            best = Some(id);
        }
    }
    best
}

/// `model`'s entry in a record's `prices`, as the record holds it (own entry, else the
/// entry of the id it is a dated form of).
#[must_use]
pub fn entry<'a>(meta: &'a Map<String, Value>, model: &str) -> Option<&'a Value> {
    let prices = meta.get("prices")?.as_object()?;
    match_id(prices.keys(), model).and_then(|id| prices.get(id))
}

/// One bucket's token counts.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tally {
    /// Uncached input tokens.
    pub input: i64,
    /// 5-minute cache-write tokens.
    pub write_5m: i64,
    /// 1-hour cache-write tokens.
    pub write_1h: i64,
    /// Cache-read tokens.
    pub read: i64,
    /// Output tokens.
    pub output: i64,
}

/// What counts cost, USD, by part. The total is the sum of the four costs; `saved` is
/// what the cached tokens cost against the same tokens at the input price (may be
/// negative: a write costs more than input).
#[derive(Default, Clone, Copy, Debug, PartialEq)]
pub struct Cost {
    /// Uncached input tokens at the input price.
    pub uncached: f64,
    /// Cache writes (5-minute and 1-hour) at their prices.
    pub cache_write: f64,
    /// Cache reads at their price.
    pub cache_read: f64,
    /// Output tokens at the output price.
    pub output: f64,
    /// The saving of the cached tokens against the input price.
    pub saved: f64,
}

impl Cost {
    /// Uncached + cache write + cache read + output.
    #[must_use]
    pub fn total(&self) -> f64 {
        self.uncached + self.cache_write + self.cache_read + self.output
    }

    /// The sum, per part.
    #[must_use]
    pub fn plus(self, o: Cost) -> Cost {
        Cost {
            uncached: self.uncached + o.uncached,
            cache_write: self.cache_write + o.cache_write,
            cache_read: self.cache_read + o.cache_read,
            output: self.output + o.output,
            saved: self.saved + o.saved,
        }
    }

    /// The parts as `uncached_usd`, `cache_write_usd`, `cache_read_usd`, `output_usd` and
    /// `saved_usd`; the caller names the total.
    #[must_use]
    pub fn breakdown(&self) -> Map<String, Value> {
        let mut m = Map::new();
        m.insert("uncached_usd".into(), json!(self.uncached));
        m.insert("cache_write_usd".into(), json!(self.cache_write));
        m.insert("cache_read_usd".into(), json!(self.cache_read));
        m.insert("output_usd".into(), json!(self.output));
        m.insert("saved_usd".into(), json!(self.saved));
        m
    }

    /// Into a usage object: `cost_usd` (the total) and the breakdown.
    pub fn priced_into(&self, usage: &mut Map<String, Value>) {
        usage.insert("cost_usd".into(), json!(self.total()));
        usage.extend(self.breakdown());
    }

    /// The parts as [`Cost::breakdown`] writes them (a missing part reads as 0), `None`
    /// when `v` names none of them.
    #[must_use]
    pub fn from_breakdown(v: &Value) -> Option<Cost> {
        let keys = [
            "uncached_usd",
            "cache_write_usd",
            "cache_read_usd",
            "output_usd",
            "saved_usd",
        ];
        if !keys.iter().any(|k| v.get(*k).is_some_and(Value::is_number)) {
            return None;
        }
        let n = |k: &str| v.get(k).and_then(Value::as_f64).unwrap_or(0.0);
        Some(Cost {
            uncached: n(keys[0]),
            cache_write: n(keys[1]),
            cache_read: n(keys[2]),
            output: n(keys[3]),
            saved: n(keys[4]),
        })
    }
}

/// One bucket's cost at input price `pi` and output price `po`. A cache rate is the
/// entry's price when set (USD at the base input price `base_in`, so the long-context
/// bucket scales it by `pi` over `base_in`), else `defaults`' rate at `pi`. `None` when a
/// non-zero count needs a rate there is none for: unpriced, never 0.
#[must_use]
pub fn bucket_cost(
    model: &str,
    t: Tally,
    pi: f64,
    po: f64,
    base_in: f64,
    prices: &Prices,
    defaults: Option<CacheDefaults>,
) -> Option<Cost> {
    let d = defaults.map(|f| f(model, pi));
    let scale = |explicit: f64| {
        if base_in > 0.0 {
            explicit * pi / base_in
        } else {
            explicit
        }
    };
    let read = prices.cache_read.map(scale).or(d.map(|d| d.read));
    let write_5m = prices.cache_write_5m.map(scale).or(d.map(|d| d.write_5m));
    let write_1h = prices.cache_write_1h.map(scale).or(d.map(|d| d.write_1h));
    // a count of 0 needs no rate
    let rate = |count: i64, r: Option<f64>| if count == 0 { Some(0.0) } else { r };
    let (r_read, r_5m, r_1h) = (
        rate(t.read, read)?,
        rate(t.write_5m, write_5m)?,
        rate(t.write_1h, write_1h)?,
    );
    let saved = t.read as f64 * (pi - r_read)
        - t.write_5m as f64 * (r_5m - pi)
        - t.write_1h as f64 * (r_1h - pi);
    Some(Cost {
        uncached: t.input as f64 * pi / 1e6,
        cache_write: (t.write_5m as f64 * r_5m + t.write_1h as f64 * r_1h) / 1e6,
        cache_read: t.read as f64 * r_read / 1e6,
        output: t.output as f64 * po / 1e6,
        saved: saved / 1e6,
    })
}

/// The cost of a base and a long-context bucket at `prices`, when BOTH base prices are
/// set; the long bucket bills at the `_long` prices (unset, the base ones).
#[must_use]
pub fn cost_of(
    model: &str,
    base: Tally,
    long: Tally,
    prices: &Prices,
    defaults: Option<CacheDefaults>,
) -> Option<Cost> {
    let (pin, pout) = (prices.input?, prices.output?);
    let lin = prices.input_long.unwrap_or(pin);
    let lout = prices.output_long.unwrap_or(pout);
    let b = bucket_cost(model, base, pin, pout, pin, prices, defaults)?;
    let l = bucket_cost(model, long, lin, lout, pin, prices, defaults)?;
    Some(b.plus(l))
}

/// What counts cost by THE ONE RULE of a provider's `usage` and of the chat's rows (#1321):
/// [`cost_of`], each cache count there is no rate for (the entry sets none and the provider
/// has no `defaults`) billed as uncached input. The rule goes count by count, so what the
/// requests cost apart sums to what their total costs.
#[must_use]
pub fn price(
    model: &str,
    base: Tally,
    long: Tally,
    prices: &Prices,
    defaults: Option<CacheDefaults>,
) -> Option<Cost> {
    let known = |t: Tally| match defaults {
        Some(_) => t,
        None => uncached_without_rate(t, prices),
    };
    cost_of(model, known(base), known(long), prices, defaults)
}

/// `t` with each cache count `prices` sets no price for moved to the uncached input.
fn uncached_without_rate(t: Tally, prices: &Prices) -> Tally {
    let split = |n: i64, price: Option<f64>| if price.is_some() { (n, 0) } else { (0, n) };
    let (read, read_in) = split(t.read, prices.cache_read);
    let (write_5m, write_5m_in) = split(t.write_5m, prices.cache_write_5m);
    let (write_1h, write_1h_in) = split(t.write_1h, prices.cache_write_1h);
    Tally {
        input: [read_in, write_5m_in, write_1h_in]
            .into_iter()
            .fold(t.input, i64::saturating_add),
        write_5m,
        write_1h,
        read,
        output: t.output,
    }
}

/// One entry of a record's `prices`.
#[derive(Clone, Copy, Debug)]
struct ModelEntry {
    input: f64,
    output: f64,
    cache_read: Option<f64>,
    cache_write_5m: Option<f64>,
}

/// A record's price list: `prices` by model, and the long-context and 1-hour prices that
/// apply to every model in it.
#[derive(Default, Clone, Debug)]
pub struct PriceBook {
    models: BTreeMap<String, ModelEntry>,
    input_long: Option<f64>,
    output_long: Option<f64>,
    cache_write_1h: Option<f64>,
}

impl PriceBook {
    /// The book of a record. An entry without a numeric `input` and `output` is no entry.
    #[must_use]
    pub fn of(meta: &Map<String, Value>) -> PriceBook {
        let price = |k: &str| meta.get(k).and_then(Value::as_f64);
        let models = meta
            .get("prices")
            .and_then(Value::as_object)
            .map(|m| {
                m.iter()
                    .filter_map(|(name, e)| {
                        let n = |k: &str| e.get(k).and_then(Value::as_f64);
                        Some((
                            name.clone(),
                            ModelEntry {
                                input: n("input")?,
                                output: n("output")?,
                                cache_read: n("cache_read"),
                                cache_write_5m: n("cache_write_5m"),
                            },
                        ))
                    })
                    .collect()
            })
            .unwrap_or_default();
        PriceBook {
            models,
            input_long: price("price_input_long_per_mtok"),
            output_long: price("price_output_long_per_mtok"),
            cache_write_1h: price("price_cache_write_1h_per_mtok"),
        }
    }

    /// The record prices no model.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.models.is_empty()
    }

    /// `model`'s prices: its own entry, else the entry of the id it is a dated form of
    /// (the longest); none = the model is unpriced.
    #[must_use]
    pub fn prices_for(&self, model: &str) -> Option<Prices> {
        let entry = self.models.get(match_id(self.models.keys(), model)?)?;
        Some(Prices {
            input: Some(entry.input),
            output: Some(entry.output),
            input_long: self.input_long,
            output_long: self.output_long,
            cache_read: entry.cache_read,
            cache_write_5m: entry.cache_write_5m,
            cache_write_1h: self.cache_write_1h,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn book(v: Value) -> PriceBook {
        PriceBook::of(v.as_object().unwrap())
    }

    fn tally(input: i64, write_5m: i64, read: i64, output: i64) -> Tally {
        Tally {
            input,
            write_5m,
            write_1h: 0,
            read,
            output,
        }
    }

    #[test]
    fn the_total_is_uncached_plus_cache_write_plus_cache_read_plus_output() {
        let b = book(
            json!({"prices": {"m": {"input": 3.0, "output": 15.0, "cache_read": 0.3, "cache_write_5m": 3.75}}}),
        );
        let p = b.prices_for("m").unwrap();
        let c = cost_of("m", tally(200, 200, 600, 50), Tally::default(), &p, None).unwrap();
        // by hand: 200*3 + 200*3.75 + 600*0.3 + 50*15 = 600 + 750 + 180 + 750 = 2280 per 1e6
        assert!((c.uncached - 600.0 / 1e6).abs() < 1e-15);
        assert!((c.cache_write - 750.0 / 1e6).abs() < 1e-15);
        assert!((c.cache_read - 180.0 / 1e6).abs() < 1e-15);
        assert!((c.output - 750.0 / 1e6).abs() < 1e-15);
        assert!((c.total() - 2280.0 / 1e6).abs() < 1e-15);
        // saved: reads 600*(3-0.3) less the writes' extra 200*(3.75-3) = 1620 - 150
        assert!((c.saved - 1470.0 / 1e6).abs() < 1e-15);
    }

    #[test]
    fn a_dated_id_takes_the_entry_of_its_undated_id_and_the_longest_wins() {
        let b = book(json!({"prices": {
            "m": {"input": 1.0, "output": 1.0},
            "m-big": {"input": 2.0, "output": 2.0},
        }}));
        assert_eq!(b.prices_for("m-20261111").unwrap().input, Some(1.0));
        assert_eq!(b.prices_for("m-big-20261111").unwrap().input, Some(2.0));
        assert_eq!(b.prices_for("m-big").unwrap().input, Some(2.0));
        assert!(
            b.prices_for("mx").is_none(),
            "a prefix without a dash is another model"
        );
        assert!(b.prices_for("other").is_none());
        let meta = json!({"prices": {"m": {"input": 1.0, "output": 1.0}}});
        assert_eq!(
            entry(meta.as_object().unwrap(), "m-1").unwrap()["input"],
            json!(1.0)
        );
    }

    #[test]
    fn no_prices_is_unpriced_never_zero() {
        let b = book(json!({}));
        assert!(b.is_empty());
        assert!(b.prices_for("m").is_none());
        // an entry missing a base price is no entry
        assert!(book(json!({"prices": {"m": {"input": 1.0}}}))
            .prices_for("m")
            .is_none());
        // a cache count with no cache price and no provider default: unpriced
        let p = book(json!({"prices": {"m": {"input": 3.0, "output": 15.0}}}))
            .prices_for("m")
            .unwrap();
        assert!(cost_of("m", tally(1, 0, 5, 1), Tally::default(), &p, None).is_none());
        assert!(cost_of("m", tally(1, 5, 0, 1), Tally::default(), &p, None).is_none());
        // the same counts without cache tokens are priced
        assert!(cost_of("m", tally(1, 0, 0, 1), Tally::default(), &p, None).is_some());
    }

    #[test]
    fn an_unset_cache_price_is_the_providers_default_rate() {
        let p = book(json!({"prices": {"claude-sonnet-5-5": {"input": 3.0, "output": 15.0}}}))
            .prices_for("claude-sonnet-5-5")
            .unwrap();
        let defaults = cache_defaults_of("anthropic_backend");
        assert!(defaults.is_some());
        assert!(cache_defaults_of("vllm_backend").is_none());
        let c = cost_of(
            "claude-sonnet-5-5",
            tally(0, 1_000_000, 1_000_000, 0),
            Tally::default(),
            &p,
            defaults,
        )
        .unwrap();
        // Sonnet 5.5 reads at 0.05x, a 5-minute write is 1.25x
        assert!((c.cache_read - 0.15).abs() < 1e-12, "{c:?}");
        assert!((c.cache_write - 3.75).abs() < 1e-12, "{c:?}");
    }

    #[test]
    fn the_long_bucket_bills_at_the_long_prices_and_scales_explicit_cache_prices() {
        let b = book(
            json!({"prices": {"m": {"input": 3.0, "output": 15.0, "cache_read": 0.3}},
                            "price_input_long_per_mtok": 6.0, "price_output_long_per_mtok": 22.5}),
        );
        let p = b.prices_for("m").unwrap();
        let c = cost_of(
            "m",
            Tally::default(),
            tally(1_000_000, 0, 1_000_000, 1_000_000),
            &p,
            None,
        )
        .unwrap();
        assert!((c.uncached - 6.0).abs() < 1e-12);
        assert!((c.output - 22.5).abs() < 1e-12);
        // the explicit read price scales with the input price: 0.3 * 6 / 3
        assert!((c.cache_read - 0.6).abs() < 1e-12);
    }

    #[test]
    fn a_breakdown_round_trips() {
        let c = Cost {
            uncached: 1.0,
            cache_write: 2.0,
            cache_read: 3.0,
            output: 4.0,
            saved: -0.5,
        };
        let v = Value::Object(c.breakdown());
        assert_eq!(Cost::from_breakdown(&v), Some(c));
        assert_eq!(Cost::from_breakdown(&json!({"usd": 1.0})), None);
    }
}
