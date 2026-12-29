//! THE USAGE OF A RUN (#1284): the `  · usage …` line a driven test prints, and the one table
//! the launcher prints from those lines at the end of a run with a model.
//!
//! A line is the provider's own `usage` reply: its counts so far, so the last line of a
//! provider holds all of them. A count that falls is a provider that began again (a kernel on a
//! fresh tree, an agent made anew): what it had before is kept and the new counts are added.
//! A test that keeps two kernels up at once, both driving a provider of the same id, is not
//! told apart.

use serde_json::Value;
use std::collections::BTreeMap;

/// What a line begins with; the provider's id and `: ` follow, then its reply as JSON.
const HEAD: &str = "  · usage ";

/// One line: the reply without its `by_*` parts.
#[must_use]
pub fn line(provider: &str, reply: &Value) -> String {
    let mut v = reply.clone();
    if let Some(o) = v.as_object_mut() {
        o.retain(|key, _| !key.starts_with("by_"));
    }
    format!("{HEAD}{provider}: {v}")
}

/// Counts of tokens and their cost.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Usage {
    /// Requests the endpoint answered.
    pub requests: i64,
    /// Input tokens that neither came from the cache nor were written to it.
    pub input: i64,
    /// Input tokens written to the cache; `None`: no reply named them.
    pub cache_write: Option<i64>,
    /// Input tokens read from the cache; `None`: no reply named them.
    pub cache_read: Option<i64>,
    /// Output tokens.
    pub output: i64,
    /// US dollars, of the part whose model has a price; `None`: no part has one.
    pub cost: Option<f64>,
    /// A part of the counts has no price.
    pub unpriced: bool,
}

impl Usage {
    /// The counts of a `usage` reply; `None` for a reply that is none (it names no `requests`).
    fn of_reply(v: &Value) -> Option<Self> {
        let n = |key: &str| v[key].as_i64();
        let requests = n("requests")?;
        let cost = v["cost_usd"].as_f64();
        let some_unpriced = v["unpriced_models"]
            .as_array()
            .is_some_and(|m| !m.is_empty());
        Some(Self {
            requests,
            input: n("input_tokens").unwrap_or(0),
            cache_write: n("cache_write_tokens"),
            cache_read: n("cache_read_tokens"),
            output: n("output_tokens").unwrap_or(0),
            cost,
            unpriced: requests > 0 && (cost.is_none() || some_unpriced),
        })
    }

    /// These counts and `o`'s.
    #[must_use]
    pub fn plus(self, o: Self) -> Self {
        fn sum<T: std::ops::Add<Output = T>>(a: Option<T>, b: Option<T>) -> Option<T> {
            match (a, b) {
                (Some(a), Some(b)) => Some(a + b),
                (a, b) => a.or(b),
            }
        }
        Self {
            requests: self.requests + o.requests,
            input: self.input + o.input,
            cache_write: sum(self.cache_write, o.cache_write),
            cache_read: sum(self.cache_read, o.cache_read),
            output: self.output + o.output,
            cost: sum(self.cost, o.cost),
            unpriced: self.unpriced || o.unpriced,
        }
    }

    /// Whether `next`, read later of the same provider, begins again: a count of it fell.
    fn begins_again(&self, next: &Self) -> bool {
        next.requests < self.requests
            || next.input < self.input
            || next.cache_write.unwrap_or(0) < self.cache_write.unwrap_or(0)
            || next.cache_read.unwrap_or(0) < self.cache_read.unwrap_or(0)
            || next.output < self.output
    }

    /// All tokens: input, cached or not, and output.
    #[must_use]
    pub fn tokens(&self) -> i64 {
        let cached = self.cache_write.unwrap_or(0) + self.cache_read.unwrap_or(0);
        self.input + cached + self.output
    }

    /// The share of all input tokens the cache served; `None`: no input, or no reply named it.
    #[must_use]
    pub fn hit_rate(&self) -> Option<f64> {
        let read = self.cache_read?;
        let prompt = self.input + self.cache_write.unwrap_or(0) + read;
        (prompt > 0).then(|| read as f64 / prompt as f64)
    }

    /// The table's cells after the name.
    fn cells(&self) -> [String; 7] {
        let count = |n: Option<i64>| n.map_or_else(|| "-".to_string(), |n| n.to_string());
        [
            self.requests.to_string(),
            self.input.to_string(),
            count(self.cache_read),
            count(self.cache_write),
            self.hit_rate()
                .map_or_else(|| "-".to_string(), |r| format!("{:.1}%", r * 100.0)),
            self.output.to_string(),
            match self.cost {
                None => "-".to_string(),
                Some(c) if self.unpriced => format!("${c:.4} + unpriced"),
                Some(c) => format!("${c:.4}"),
            },
        ]
    }
}

/// The usage a test's log holds, every provider it drove together; `None` when it holds no line.
#[must_use]
pub fn of_log(log: &str) -> Option<Usage> {
    // per provider: what it counted before it last began again, and its newest counts
    let mut seen: BTreeMap<&str, (Usage, Usage)> = BTreeMap::new();
    for l in log.lines() {
        let Some((provider, reply)) = l.strip_prefix(HEAD).and_then(|r| r.split_once(": ")) else {
            continue;
        };
        // a refused or failed read is no counts
        let Some(now) = serde_json::from_str::<Value>(reply)
            .ok()
            .and_then(|v| Usage::of_reply(&v))
        else {
            continue;
        };
        let (before, newest) = seen.entry(provider).or_default();
        if newest.begins_again(&now) {
            *before = before.plus(*newest);
        }
        *newest = now;
    }
    seen.into_values()
        .map(|(before, newest)| before.plus(newest))
        .reduce(Usage::plus)
}

/// The table: a line per test, then the total. `None` when no test has usage.
#[must_use]
pub fn table(tests: &[(String, Usage)]) -> Option<String> {
    let total = tests.iter().map(|(_, u)| *u).reduce(Usage::plus)?;
    let head = [
        "requests",
        "uncached input",
        "cache read",
        "cache write",
        "hit rate",
        "output",
        "cost",
    ]
    .map(str::to_string);
    let mut rows = vec![("usage per test".to_string(), head)];
    rows.extend(tests.iter().map(|(name, u)| (name.clone(), u.cells())));
    rows.push(("total".to_string(), total.cells()));
    let (mut name, mut widths) = (0, [0; 7]);
    for (n, cells) in &rows {
        name = name.max(n.chars().count());
        for (w, c) in widths.iter_mut().zip(cells) {
            *w = c.chars().count().max(*w);
        }
    }
    let lines: Vec<String> = rows
        .iter()
        .map(|(n, cells)| {
            let mut l = format!("  {n:<name$}");
            for (c, w) in cells.iter().zip(widths) {
                l.push_str(&format!("  {c:>w$}"));
            }
            l
        })
        .collect();
    Some(lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A reply as a provider with cache counts and prices gives it, on made-up numbers.
    fn reply(requests: i64, input: i64, write: i64, read: i64, output: i64, cost: f64) -> Value {
        json!({"requests": requests, "input_tokens": input, "cache_write_tokens": write, "cache_read_tokens": read,
               "output_tokens": output, "prompt_tokens": input + write + read, "cost_usd": cost,
               "by_model": {"m": {"requests": requests}}, "by_agent": {}})
    }

    #[test]
    fn a_line_leaves_the_parts_out_and_reads_back() {
        let l = line("prov", &reply(2, 100, 50, 850, 40, 0.25));
        assert!(
            l.starts_with("  · usage prov: {") && !l.contains("by_"),
            "{l}"
        );
        assert_eq!(
            of_log(&l),
            Some(Usage {
                requests: 2,
                input: 100,
                cache_write: Some(50),
                cache_read: Some(850),
                output: 40,
                cost: Some(0.25),
                unpriced: false
            })
        );
    }

    #[test]
    fn the_last_line_of_a_provider_counts_and_the_providers_add_up() {
        let log = [
            "# agentic.plan:rust · a title".to_string(),
            line("a", &reply(1, 100, 0, 0, 10, 0.1)),
            line("b", &reply(1, 7, 0, 3, 5, 0.5)),
            "  · usage a: refused {\"error\":\"busy\"}".to_string(),
            line("a", &reply(4, 200, 50, 750, 60, 0.4)),
            "  · usage a: failed no answer".to_string(),
            "E2E-VERDICT: PASS".to_string(),
        ]
        .join("\n");
        let u = of_log(&log).expect("usage");
        assert_eq!((u.requests, u.input, u.output), (5, 207, 65));
        assert_eq!((u.cache_write, u.cache_read), (Some(50), Some(753)));
        assert!((u.cost.expect("a cost") - 0.9).abs() < 1e-9);
        assert_eq!(of_log("E2E-VERDICT: PASS"), None);
    }

    #[test]
    fn a_provider_that_begins_again_keeps_what_it_had() {
        let log = [
            line("a", &reply(3, 300, 0, 0, 30, 0.3)),
            line("a", &reply(1, 100, 0, 0, 10, 0.1)),
            line("a", &reply(2, 150, 0, 0, 20, 0.2)),
        ]
        .join("\n");
        let u = of_log(&log).expect("usage");
        assert_eq!((u.requests, u.input, u.output), (5, 450, 50));
    }

    #[test]
    fn the_table_has_a_line_per_test_then_the_total() {
        let of = |v: Value| Usage::of_reply(&v).expect("a reply");
        let tests = [
            (
                "agentic.plan:rust".to_string(),
                of(reply(4, 100, 100, 800, 60, 0.4)),
            ),
            (
                "coding.gated_write:rust".to_string(),
                of(
                    json!({"requests": 2, "input_tokens": 1000, "cache_write_tokens": null, "cache_read_tokens": null, "output_tokens": 7}),
                ),
            ),
        ];
        let t = table(&tests).expect("a table");
        let rows: Vec<Vec<&str>> = t
            .lines()
            .map(|l| {
                l.split("  ")
                    .map(str::trim)
                    .filter(|c| !c.is_empty())
                    .collect()
            })
            .collect();
        assert_eq!(
            rows,
            [
                vec![
                    "usage per test",
                    "requests",
                    "uncached input",
                    "cache read",
                    "cache write",
                    "hit rate",
                    "output",
                    "cost"
                ],
                vec![
                    "agentic.plan:rust",
                    "4",
                    "100",
                    "800",
                    "100",
                    "80.0%",
                    "60",
                    "$0.4000"
                ],
                vec![
                    "coding.gated_write:rust",
                    "2",
                    "1000",
                    "-",
                    "-",
                    "-",
                    "7",
                    "-"
                ],
                vec![
                    "total",
                    "6",
                    "1100",
                    "800",
                    "100",
                    "40.0%",
                    "67",
                    "$0.4000 + unpriced"
                ],
            ],
            "{t}"
        );
        let ends: Vec<usize> = t.lines().map(|l| l.chars().count()).collect();
        assert!(ends.windows(2).all(|w| w[0] == w[1]), "aligned: {t}");
        assert_eq!(table(&[]), None);
    }
}
