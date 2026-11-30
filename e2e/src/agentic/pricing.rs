//! THE METER REPORT — one row per test from a run's `meter.jsonl` (the meter,
//! [`crate::meter`]).
//!
//! ```text
//! fantastic-e2e meter-report e2e/runs/<stamp> [e2e/runs/<stamp> …]
//! ```
//!
//! Per test: verdict (`SUMMARY.txt`), model requests (passes, sub-AIs included), prompt
//! tokens summed / peak, completion tokens, model time (sum of request durations), mean
//! time to first byte, the wall span from the first request to the last, and the dollar
//! cost. Prompt and completion counts are the endpoint's own `usage`; a request that
//! streamed no usage (cut, timed out) is counted in `cut`.
//!
//! THE COST is computed from the token totals and the prices in the environment — no
//! model name in code. `ANTHROPIC_PRICE_INPUT_PER_MTOK` and
//! `ANTHROPIC_PRICE_OUTPUT_PER_MTOK` (USD per million tokens) give the base rate;
//! `ANTHROPIC_PRICE_CACHE_READ_PER_MTOK` and `ANTHROPIC_PRICE_CACHE_WRITE_PER_MTOK` the
//! cache tiers (unset: those tokens bill at the input rate). A model with a long-context
//! tier names it with `ANTHROPIC_LONG_CONTEXT_THRESHOLD_TOKENS` (a request whose prompt
//! is above it) and `ANTHROPIC_PRICE_INPUT_LONG_PER_MTOK` /
//! `ANTHROPIC_PRICE_OUTPUT_LONG_PER_MTOK`; the report then says how many requests were
//! priced at that tier. Unset base prices: no cost column.

use crate::Result;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;

/// The prices of the environment (USD per million tokens).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Prices {
    /// `ANTHROPIC_PRICE_INPUT_PER_MTOK`.
    pub input: Option<f64>,
    /// `ANTHROPIC_PRICE_OUTPUT_PER_MTOK`.
    pub output: Option<f64>,
    /// `ANTHROPIC_PRICE_CACHE_READ_PER_MTOK`.
    pub read: Option<f64>,
    /// `ANTHROPIC_PRICE_CACHE_WRITE_PER_MTOK`.
    pub write: Option<f64>,
    /// `ANTHROPIC_LONG_CONTEXT_THRESHOLD_TOKENS`.
    pub long_at: Option<i64>,
    /// `ANTHROPIC_PRICE_INPUT_LONG_PER_MTOK`.
    pub input_long: Option<f64>,
    /// `ANTHROPIC_PRICE_OUTPUT_LONG_PER_MTOK`.
    pub output_long: Option<f64>,
}

/// The prices `env` names: a variable that is unset or empty is `None`.
///
/// # Errors
/// A variable that is set and is not a number.
pub fn price_env_with(env: impl Fn(&str) -> Option<String>) -> Result<Prices> {
    fn num<T: std::str::FromStr>(env: &impl Fn(&str) -> Option<String>, var: &str) -> Result<Option<T>> {
        match env(var).filter(|v| !v.is_empty()) {
            None => Ok(None),
            Some(v) => v.trim().parse::<T>().map(Some).map_err(|_| format!("{var}={v:?} is not a number").into()),
        }
    }
    Ok(Prices {
        input: num(&env, "ANTHROPIC_PRICE_INPUT_PER_MTOK")?,
        output: num(&env, "ANTHROPIC_PRICE_OUTPUT_PER_MTOK")?,
        read: num(&env, "ANTHROPIC_PRICE_CACHE_READ_PER_MTOK")?,
        write: num(&env, "ANTHROPIC_PRICE_CACHE_WRITE_PER_MTOK")?,
        long_at: num(&env, "ANTHROPIC_LONG_CONTEXT_THRESHOLD_TOKENS")?,
        input_long: num(&env, "ANTHROPIC_PRICE_INPUT_LONG_PER_MTOK")?,
        output_long: num(&env, "ANTHROPIC_PRICE_OUTPUT_LONG_PER_MTOK")?,
    })
}

/// [`price_env_with`] over this process's environment.
///
/// # Errors
/// As [`price_env_with`].
pub fn price_env() -> Result<Prices> {
    price_env_with(|k| std::env::var(k).ok())
}

fn int(r: &Value, key: &str) -> i64 {
    let v = &r[key];
    v.as_i64().or_else(|| v.as_f64().map(|f| f as i64)).unwrap_or(0)
}

/// Dollars for one request, and whether it was priced at the long-context tier.
/// The prompt is input + cache write + cache read (Anthropic) or the prompt with its
/// cached part (OpenAI shape): the uncached input is what is left after both.
#[must_use]
pub fn request_usd(r: &Value, prices: &Prices) -> (Option<f64>, bool) {
    let (Some(p_in), Some(p_out)) = (prices.input, prices.output) else { return (None, false) };
    if r["prompt_tokens"].is_null() {
        return (None, false);
    }
    let pt = int(r, "prompt_tokens");
    let (ct, cw, cr) = (int(r, "completion_tokens"), int(r, "cache_write_tokens"), int(r, "cached_tokens"));
    let long = prices.long_at.is_some_and(|at| at != 0) && prices.input_long.is_some() && pt > prices.long_at.unwrap_or(0);
    let (inp, mut out) = if long { (prices.input_long.unwrap_or(p_in), prices.output_long) } else { (p_in, Some(p_out)) };
    if long && prices.output_long.is_none() {
        out = Some(p_out);
    }
    let out = out.unwrap_or(p_out);
    let rd = prices.read.unwrap_or(inp);
    let wr = prices.write.unwrap_or(inp);
    let usd = ((pt - cw - cr) as f64 * inp + cr as f64 * rd + cw as f64 * wr + ct as f64 * out) / 1_000_000.0;
    (Some(usd), long)
}

/// One test's row.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    /// Model requests.
    pub req: u64,
    /// Requests that streamed no usage.
    pub cut: u64,
    /// Prompt tokens summed.
    pub prompt: i64,
    /// The largest prompt.
    pub peak: i64,
    /// Completion tokens summed.
    pub compl: i64,
    /// The sum of request durations.
    pub model_s: f64,
    /// Every request's time to first byte.
    pub ttfb: Vec<f64>,
    /// The first request's start.
    pub t0: f64,
    /// The last request's end.
    pub t1: f64,
    /// Dollars.
    pub usd: f64,
    /// Was any request priced?
    pub usd_known: bool,
    /// Requests priced at the long-context tier.
    pub long: u64,
    /// The verdict word of `SUMMARY.txt` (`?` when it has none).
    pub verdict: String,
    /// `t1 - t0`.
    pub span_s: f64,
    /// The mean time to first byte.
    pub ttfb_mean: f64,
}

/// The tests of one run dir: its `meter.jsonl` summed per test tag, each with its
/// verdict from `SUMMARY.txt`.
///
/// # Errors
/// A missing or malformed `meter.jsonl`.
pub fn rows(run: &Path, prices: &Prices) -> Result<BTreeMap<String, Row>> {
    let mut verdicts: BTreeMap<String, String> = BTreeMap::new();
    if let Ok(summary) = std::fs::read_to_string(run.join("SUMMARY.txt")) {
        for line in summary.lines() {
            let parts: Vec<&str> = line.split('\t').collect();
            if parts.len() >= 2 {
                verdicts.insert(parts[1].to_string(), parts[0].to_string());
            }
        }
    }
    let text = std::fs::read_to_string(run.join("meter.jsonl")).map_err(|e| format!("{}: {e}", run.join("meter.jsonl").display()))?;
    let mut out: BTreeMap<String, Row> = BTreeMap::new();
    for line in text.lines() {
        let r: Value = serde_json::from_str(line).map_err(|e| format!("meter.jsonl: {e}: {line:?}"))?;
        let tag = r["tag"].as_str().ok_or_else(|| format!("meter.jsonl: a row with no tag: {line:?}"))?.to_string();
        let r_t0 = r["t0"].as_f64().ok_or_else(|| format!("meter.jsonl: a row with no t0: {line:?}"))?;
        let t = out.entry(tag).or_insert_with(|| Row {
            req: 0,
            cut: 0,
            prompt: 0,
            peak: 0,
            compl: 0,
            model_s: 0.0,
            ttfb: Vec::new(),
            t0: r_t0,
            t1: r_t0,
            usd: 0.0,
            usd_known: false,
            long: 0,
            verdict: String::new(),
            span_s: 0.0,
            ttfb_mean: 0.0,
        });
        t.req += 1;
        let (usd, long) = request_usd(&r, prices);
        if let Some(u) = usd {
            t.usd += u;
            t.usd_known = true;
        }
        t.long += u64::from(long);
        if r["prompt_tokens"].is_null() {
            t.cut += 1;
        } else {
            let pt = int(&r, "prompt_tokens");
            t.prompt += pt;
            t.peak = t.peak.max(pt);
            t.compl += int(&r, "completion_tokens");
        }
        let dur = r["dur"].as_f64().unwrap_or(0.0);
        t.model_s += dur;
        if let Some(f) = r["ttfb"].as_f64() {
            t.ttfb.push(f);
        }
        t.t0 = t.t0.min(r_t0);
        t.t1 = t.t1.max(r_t0 + dur);
    }
    for (tag, t) in &mut out {
        t.verdict = verdicts.get(tag).cloned().unwrap_or_else(|| "?".to_string());
        t.span_s = t.t1 - t.t0;
        t.ttfb_mean = if t.ttfb.is_empty() { 0.0 } else { t.ttfb.iter().sum::<f64>() / t.ttfb.len() as f64 };
    }
    Ok(out)
}

/// `n` with thousands separators (Python's `{n:,}`).
#[must_use]
pub fn commas(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 {
        format!("-{out}")
    } else {
        out
    }
}

/// The report: the table, a total, and — when priced — the cost note.
#[must_use]
pub fn report(all: &BTreeMap<String, Row>, prices: &Prices) -> String {
    let priced = all.values().any(|t| t.usd_known);
    let usd_head = if priced { format!(" {:>8}", "usd") } else { String::new() };
    let head = format!(
        "{:<40} {:<7} {:>4} {:>3} {:>11} {:>7} {:>9} {:>8} {:>7} {:>5}{usd_head}",
        "test", "verdict", "req", "cut", "prompt_tok", "peak", "compl_tok", "model_s", "span_s", "ttfb"
    );
    let rule = "-".repeat(head.chars().count());
    let mut lines = vec![head, rule.clone()];
    let (mut req, mut prompt, mut compl, mut model_s, mut usd, mut long) = (0u64, 0i64, 0i64, 0.0f64, 0.0f64, 0u64);
    for (tag, t) in all {
        let usd_cell = if priced { format!(" {:>8.2}", t.usd) } else { String::new() };
        lines.push(format!(
            "{tag:<40} {:<7} {:>4} {:>3} {:>11} {:>7} {:>9} {:>8.0} {:>7.0} {:>5.1}{usd_cell}",
            t.verdict,
            t.req,
            t.cut,
            commas(t.prompt),
            commas(t.peak),
            commas(t.compl),
            t.model_s,
            t.span_s,
            t.ttfb_mean
        ));
        req += t.req;
        prompt += t.prompt;
        compl += t.compl;
        model_s += t.model_s;
        usd += t.usd;
        long += t.long;
    }
    lines.push(rule);
    let usd_total = if priced { format!(" {usd:>8.2}") } else { String::new() };
    lines.push(format!(
        "{:<40} {:<7} {req:>4} {:>3} {:>11} {:>7} {:>9} {model_s:>8.0}{usd_total}",
        "TOTAL",
        "",
        "",
        commas(prompt),
        "",
        commas(compl)
    ));
    if priced {
        let show = |v: Option<f64>| v.map_or_else(|| "None".to_string(), |x| format!("{x}"));
        lines.push(String::new());
        lines.push(format!(
            "cost: USD, from ANTHROPIC_PRICE_* in this environment (input {}, output {} per MTok)",
            show(prices.input),
            show(prices.output)
        ));
        if prices.read.is_none() || prices.write.is_none() {
            lines.push("      cache tiers without a price bill at the input rate".to_string());
        }
        if let Some(at) = prices.long_at.filter(|a| *a != 0) {
            lines.push(format!(
                "      long-context tier above {} prompt tokens: {long} request(s) priced at it",
                commas(at)
            ));
        }
    }
    lines.join("\n")
}

/// `fantastic-e2e meter-report <run dir> [<run dir> …]`: print the report of the runs
/// named, later dirs winning a test tag both name. Returns the exit code.
#[must_use]
pub fn report_main(args: &[String]) -> i32 {
    let prices = match price_env() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("meter-report: {e}");
            return 1;
        }
    };
    let mut all: BTreeMap<String, Row> = BTreeMap::new();
    for a in args {
        match rows(Path::new(a), &prices) {
            Ok(r) => all.extend(r),
            Err(e) => {
                eprintln!("meter-report: {e}");
                return 1;
            }
        }
    }
    println!("{}", report(&all, &prices));
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn env(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |k| pairs.iter().find(|(n, _)| *n == k).map(|(_, v)| (*v).to_string())
    }

    fn priced() -> Prices {
        price_env_with(env(&[
            ("ANTHROPIC_PRICE_INPUT_PER_MTOK", "3"),
            ("ANTHROPIC_PRICE_OUTPUT_PER_MTOK", "15"),
            ("ANTHROPIC_PRICE_CACHE_READ_PER_MTOK", "0.3"),
            ("ANTHROPIC_PRICE_CACHE_WRITE_PER_MTOK", "3.75"),
        ]))
        .unwrap()
    }

    #[test]
    fn the_prices_come_from_the_environment_only() {
        assert_eq!(price_env_with(env(&[])).unwrap(), Prices::default());
        let p = price_env_with(env(&[
            ("ANTHROPIC_PRICE_INPUT_PER_MTOK", "3"),
            ("ANTHROPIC_PRICE_OUTPUT_PER_MTOK", ""),
            ("ANTHROPIC_LONG_CONTEXT_THRESHOLD_TOKENS", "200000"),
        ]))
        .unwrap();
        assert_eq!((p.input, p.output, p.long_at), (Some(3.0), None, Some(200_000)));
        assert!(price_env_with(env(&[("ANTHROPIC_PRICE_INPUT_PER_MTOK", "cheap")])).is_err());
    }

    #[test]
    fn a_request_is_priced_by_its_uncached_input_its_cache_tiers_and_its_output() {
        let r = json!({"prompt_tokens": 1_000_000, "completion_tokens": 100_000, "cached_tokens": 400_000, "cache_write_tokens": 100_000});
        let (usd, long) = request_usd(&r, &priced());
        // (500k * 3 + 400k * 0.3 + 100k * 3.75 + 100k * 15) / 1M
        assert!((usd.unwrap() - (1.5 + 0.12 + 0.375 + 1.5)).abs() < 1e-9);
        assert!(!long);
        // no base price, or a cut request: no cost
        assert_eq!(request_usd(&r, &Prices::default()), (None, false));
        assert_eq!(request_usd(&json!({"prompt_tokens": null}), &priced()), (None, false));
        // the cache tiers bill at the input rate when they have no price
        let flat = price_env_with(env(&[("ANTHROPIC_PRICE_INPUT_PER_MTOK", "2"), ("ANTHROPIC_PRICE_OUTPUT_PER_MTOK", "10")])).unwrap();
        let (usd, _) = request_usd(&json!({"prompt_tokens": 1_000_000, "cached_tokens": 600_000, "completion_tokens": 0}), &flat);
        assert!((usd.unwrap() - 2.0).abs() < 1e-9);
    }

    #[test]
    fn a_prompt_above_the_threshold_is_priced_at_the_long_tier() {
        let p = price_env_with(env(&[
            ("ANTHROPIC_PRICE_INPUT_PER_MTOK", "3"),
            ("ANTHROPIC_PRICE_OUTPUT_PER_MTOK", "15"),
            ("ANTHROPIC_LONG_CONTEXT_THRESHOLD_TOKENS", "200000"),
            ("ANTHROPIC_PRICE_INPUT_LONG_PER_MTOK", "6"),
        ]))
        .unwrap();
        // the long output price is unset: the base output rate is kept
        let (usd, long) = request_usd(&json!({"prompt_tokens": 300_000, "completion_tokens": 10_000}), &p);
        assert!(long);
        assert!((usd.unwrap() - (1.8 + 0.15)).abs() < 1e-9);
        let (usd, long) = request_usd(&json!({"prompt_tokens": 200_000, "completion_tokens": 0}), &p);
        assert!(!long);
        assert!((usd.unwrap() - 0.6).abs() < 1e-9);
    }

    #[test]
    fn thousands_are_separated() {
        assert_eq!([commas(0), commas(999), commas(1000), commas(1_234_567), commas(-12_345)], ["0", "999", "1,000", "1,234,567", "-12,345"]);
    }

    fn run_dir(meter: &[Value], summary: &str) -> std::path::PathBuf {
        let d = crate::oslayer::mkdtemp("e2e-unit-meter-").unwrap();
        let text: Vec<String> = meter.iter().map(Value::to_string).collect();
        std::fs::write(d.join("meter.jsonl"), text.join("\n") + "\n").unwrap();
        std::fs::write(d.join("SUMMARY.txt"), summary).unwrap();
        d
    }

    #[test]
    fn a_run_dir_is_summed_per_test_with_its_verdict() {
        let d = run_dir(
            &[
                json!({"tag": "g.a", "t0": 100.0, "dur": 2.0, "ttfb": 0.5, "prompt_tokens": 1000, "completion_tokens": 100, "cached_tokens": 500}),
                json!({"tag": "g.a", "t0": 103.0, "dur": 4.0, "ttfb": 1.5, "prompt_tokens": 3000, "completion_tokens": 300}),
                json!({"tag": "g.a", "t0": 110.0, "dur": 1.0, "prompt_tokens": null}),
                json!({"tag": "g.b", "t0": 50.0, "dur": 1.0, "ttfb": 0.25, "prompt_tokens": 10, "completion_tokens": 1}),
            ],
            "PASS\tg.a\t12s\nFAIL\tg.b\t3s\nnot a row\n",
        );
        let p = priced();
        let r = rows(&d, &p).unwrap();
        let a = &r["g.a"];
        assert_eq!((a.req, a.cut, a.prompt, a.peak, a.compl), (3, 1, 4000, 3000, 400));
        assert_eq!(a.verdict, "PASS");
        assert!((a.model_s - 7.0).abs() < 1e-9 && (a.span_s - 11.0).abs() < 1e-9 && (a.ttfb_mean - 1.0).abs() < 1e-9);
        // 500 uncached + 500 cached, then 3000 uncached, in; 400 out
        let want = (500.0 * 3.0 + 500.0 * 0.3 + 100.0 * 15.0 + 3000.0 * 3.0 + 300.0 * 15.0) / 1e6;
        assert!(a.usd_known && (a.usd - want).abs() < 1e-9, "{} {want}", a.usd);
        assert_eq!(r["g.b"].verdict, "FAIL");
        // a tag the SUMMARY does not name reads `?`
        let d2 = run_dir(&[json!({"tag": "g.c", "t0": 1.0, "dur": 1.0, "prompt_tokens": 5, "completion_tokens": 5})], "");
        assert_eq!(rows(&d2, &p).unwrap()["g.c"].verdict, "?");
        for x in [d, d2] {
            std::fs::remove_dir_all(x).unwrap();
        }
    }

    #[test]
    fn the_report_has_the_columns_the_total_and_the_cost_note() {
        let d = run_dir(
            &[json!({"tag": "g.a", "t0": 0.0, "dur": 2.0, "ttfb": 0.5, "prompt_tokens": 1234567, "completion_tokens": 1000})],
            "PASS\tg.a\n",
        );
        let p = priced();
        let text = report(&rows(&d, &p).unwrap(), &p);
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines[0].starts_with("test ") && lines[0].ends_with("    usd"), "{}", lines[0]);
        assert!(lines[1].chars().all(|c| c == '-'));
        assert!(lines[2].starts_with("g.a") && lines[2].contains("PASS") && lines[2].contains("1,234,567"), "{}", lines[2]);
        assert!(lines[4].starts_with("TOTAL") && lines[4].contains("1,234,567"), "{}", lines[4]);
        assert!(text.contains("cost: USD, from ANTHROPIC_PRICE_* in this environment (input 3, output 15 per MTok)"));
        assert!(!text.contains("cache tiers without a price"));
        // unpriced: no usd column, no cost note
        let plain = report(&rows(&d, &Prices::default()).unwrap(), &Prices::default());
        assert!(!plain.contains("usd") && !plain.contains("cost:"));
        // the CLI: the report of a run dir, and a dir with no meter is an error
        let dir = d.display().to_string();
        assert_eq!(report_main(&[dir]), 0);
        assert_eq!(report_main(&["/nonexistent/run".to_string()]), 1);
        std::fs::remove_dir_all(d).unwrap();
    }
}
