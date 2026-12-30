//! THE STOP OF A PAID RUN (#1284): a run started with `--budget` ends itself when a test reads
//! too little from the provider's cache or uses more tokens than the budget gives it.
//!
//! A driven test prints one `  · request …` line per answered request of its chat ([`Requests`],
//! from the counts the chat's own rows keep) beside its `  · usage …` lines ([`super::usage`]);
//! the launcher reads both off the logs while the tests run ([`over`], [`cache_rule`]).
//!
//! A request whose history was rewritten (a fold, a recall, a refold, a clear or a compaction)
//! reads little by design: it says so on its line and the cache rules pass over it. So a test
//! that folds on purpose needs no mark, and waste between its folds still stops the run.

use super::usage;
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// What a line begins with; the chat's id and `: ` follow, then the request as JSON.
const HEAD: &str = "  · request ";
/// A chat's first requests, which fill the cache.
const WARM_UP: usize = 2;
/// The least share of its repeated input a chat reads from the cache: of what its request before
/// had sent already. What is new in a request (a long reply it reads) is in no cache yet.
const FLOOR: f64 = 0.5;
/// How many judged requests the share is taken over at the least.
const JUDGED: usize = 3;
/// A prompt shorter than this is not judged after: providers cache none that short.
const CACHEABLE: i64 = 4096;

/// One chat's requests, read off its rows as they land.
#[derive(Debug, Default)]
pub struct Requests {
    chat: String,
    row: i64,
    rewrites: i64,
    prompt: i64,
}

impl Requests {
    /// The requests of `chat`, none read yet.
    #[must_use]
    pub fn new(chat: &str) -> Self {
        Self {
            chat: chat.to_string(),
            ..Self::default()
        }
    }

    /// The row of the last request read, where the next read begins.
    #[must_use]
    pub fn row(&self) -> i64 {
        self.row
    }

    /// The line of each request `rows` (oldest first) hold after the last one read. A request the
    /// endpoint counted nothing for has none.
    pub fn take(&mut self, rows: &[Value]) -> Vec<String> {
        let mut out = Vec::new();
        for r in rows {
            let (Some(row), a) = (r["id"].as_i64(), &r["attributes"]) else {
                continue;
            };
            if row <= self.row || !a["totals"].is_object() {
                continue;
            }
            self.row = row;
            let n = |v: &Value| v.as_i64().unwrap_or(0);
            let totals = &a["totals"];
            let rewrites = n(&totals["folds"]) + n(&totals["recalls"]) + n(&totals["refolds"]);
            let w = &a["window"];
            let Some(uncached) = w["prompt"].as_i64() else {
                self.rewrites = rewrites;
                continue;
            };
            let prompt = uncached + n(&w["cache_read"]) + n(&w["cache_write"]);
            let output = n(&a["used"]["pass"]["pass"]["accepted"]["completion"]);
            // a fold that takes rows away starts the chat's list of parts anew: its request may
            // be the longer one, and the fold counts say nothing of it
            let anew = self.prompt > 0 && a["parts"]["full"] == true;
            let rewrote = rewrites != self.rewrites || prompt < self.prompt || anew;
            (self.rewrites, self.prompt) = (rewrites, prompt);
            let v = json!({"row": row, "prompt": prompt, "cache_read": w["cache_read"], "output": output, "rewrote": rewrote});
            out.push(format!("{HEAD}{}: {v}", self.chat));
        }
        out
    }
}

/// The tokens a test has used so far: its providers' own counts, which it prints once a minute, or
/// what its requests since then add up to when that is more.
fn used(log: &str) -> i64 {
    let requests = log.lines().filter_map(|l| {
        let (_, v) = l.strip_prefix(HEAD)?.split_once(": ")?;
        let v: Value = serde_json::from_str(v).ok()?;
        Some(v["prompt"].as_i64()? + v["output"].as_i64()?)
    });
    let counted = usage::of_log(log).map_or(0, |u| u.tokens());
    counted.max(requests.sum())
}

/// What the cache rules keep of one chat while its lines are read.
#[derive(Default)]
struct Chat {
    row: i64,
    requests: usize,
    before: i64,
    judged: usize,
    prompt: i64,
    read: i64,
    missed: usize,
}

/// Why the test whose log this is stops for its cache, or `None`: after the first [`WARM_UP`]
/// requests of a chat, two in a row read nothing, or they read under [`FLOOR`] of what
/// they repeat. A provider that names no cache count is not judged.
#[must_use]
pub fn cache_rule(log: &str) -> Option<String> {
    let mut chats: BTreeMap<&str, Chat> = BTreeMap::new();
    for l in log.lines() {
        let Some((chat, v)) = l.strip_prefix(HEAD).and_then(|r| r.split_once(": ")) else {
            continue;
        };
        let Ok(v) = serde_json::from_str::<Value>(v) else {
            continue;
        };
        let (row, prompt) = (
            v["row"].as_i64().unwrap_or(0),
            v["prompt"].as_i64().unwrap_or(0),
        );
        let c = chats.entry(chat).or_default();
        // the rows began again: a chat of the same id on a fresh store
        if row <= c.row {
            *c = Chat::default();
        }
        let before = std::mem::replace(&mut c.before, prompt);
        c.row = row;
        c.requests += 1;
        let Some(read) = v["cache_read"].as_i64() else {
            continue;
        };
        if c.requests <= WARM_UP || v["rewrote"] == true || before < CACHEABLE {
            c.missed = 0;
            continue;
        }
        c.missed = if read == 0 { c.missed + 1 } else { 0 };
        if c.missed == 2 {
            return Some(format!(
                "{chat} read nothing from the cache on 2 requests in a row (the last: {prompt} input tokens)"
            ));
        }
        c.judged += 1;
        c.prompt += prompt.min(before);
        c.read += read;
        #[allow(clippy::cast_precision_loss)]
        let share = c.read as f64 / c.prompt.max(1) as f64;
        if c.judged >= JUDGED && share < FLOOR {
            return Some(format!(
                "{chat} read {:.0}% of its repeated input from the cache over {} requests (the floor is {:.0}%)",
                share * 100.0,
                c.judged,
                FLOOR * 100.0
            ));
        }
    }
    None
}

/// The tokens a run may use, input and output together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budget {
    /// One test.
    pub test: i64,
    /// All tests of the run.
    pub run: i64,
}

impl std::str::FromStr for Budget {
    type Err = String;

    /// `TEST/RUN`, each a number of tokens, `k` and `M` for thousands and millions.
    fn from_str(s: &str) -> Result<Self, String> {
        let tokens = |t: &str| {
            let (digits, by) = match t.as_bytes().last() {
                Some(b'k') => (&t[..t.len() - 1], 1_000),
                Some(b'M') => (&t[..t.len() - 1], 1_000_000),
                _ => (t, 1),
            };
            let n = digits.parse::<i64>().ok().filter(|n| *n > 0)?;
            n.checked_mul(by)
        };
        s.split_once('/')
            .and_then(|(test, run)| {
                Some(Self {
                    test: tokens(test)?,
                    run: tokens(run)?,
                })
            })
            .ok_or_else(|| format!("--budget takes TEST/RUN in tokens, as 3M/20M, got {s:?}"))
    }
}

/// Why the run stops now, with the test it stops for, or `None`: `logs` are its paid tests' logs so
/// far, `(name, text)`.
#[must_use]
pub fn over(logs: &[(String, String)], budget: Budget) -> Option<(String, String)> {
    let mut all = 0;
    let mut most: Option<(i64, &str)> = None;
    for (name, log) in logs {
        if let Some(why) = cache_rule(log) {
            return Some((name.clone(), why));
        }
        let used = used(log);
        if used > budget.test {
            let why = format!(
                "{used} tokens used, over the test's budget of {}",
                budget.test
            );
            return Some((name.clone(), why));
        }
        all += used;
        most = most.max(Some((used, name)));
    }
    let (_, name) = most?;
    (all > budget.run).then(|| {
        let why = format!(
            "{all} tokens used by the run, over its budget of {}; this test used the most",
            budget.run
        );
        (name.to_string(), why)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An answer's row: its request's counts, and the chat's fold counts after it.
    fn row(id: i64, uncached: i64, read: Value, folds: i64) -> Value {
        json!({"id": id, "role": "assistant", "attributes": {
            "window": {"prompt": uncached, "cache_read": read, "cache_write": 0},
            "used": {"pass": {"pass": {"accepted": {"completion": 7}}}},
            "totals": {"folds": folds, "recalls": 0, "refolds": 0}}})
    }
    fn log(rows: &[Value]) -> String {
        Requests::new("ai").take(rows).join("\n")
    }

    #[test]
    fn each_request_is_told_once_and_a_rewritten_history_is_named() {
        let mut r = Requests::new("ai");
        let first = [
            json!({"id": 1, "role": "user"}),
            row(2, 5000, json!(0), 0),
            row(4, 100, json!(5000), 0),
        ];
        let told = r.take(&first);
        assert_eq!(told.len(), 2);
        assert!(told[1].contains(r#""prompt":5100"#) && told[1].contains(r#""rewrote":false"#));
        assert!(r.take(&first).is_empty(), "a row read is not told again");
        let next = r.take(&[row(6, 6000, json!(0), 3), row(8, 3000, json!(0), 3)]);
        assert!(next[0].contains(r#""rewrote":true"#), "a fold: {next:?}");
        assert!(next[1].contains(r#""rewrote":true"#), "a clear: {next:?}");
        assert!(r
            .take(&[json!({"id": 9, "attributes": {"totals": {}, "window": {}}})])
            .is_empty());
    }

    /// Two folds in a row, each request longer than the one before: nothing is wasted.
    #[test]
    fn a_history_started_anew_is_a_rewritten_one_though_its_request_grew() {
        let anew = |id: i64, uncached: i64| {
            let mut r = row(id, uncached, json!(0), 0);
            r["attributes"]["parts"] = json!({"full": true, "list": []});
            r
        };
        let mut rows = vec![anew(1, 5000), row(2, 100, json!(5000), 0)];
        rows.extend([anew(3, 6100), anew(4, 6500)]);
        let told = Requests::new("ai").take(&rows);
        assert!(
            told[0].contains(r#""rewrote":false"#),
            "the first: {told:?}"
        );
        assert!(told[2..].iter().all(|l| l.contains(r#""rewrote":true"#)));
        assert_eq!(cache_rule(&log(&rows)), None);
    }

    #[test]
    fn two_requests_that_read_nothing_stop_the_test() {
        let warm = [row(1, 5000, json!(0), 0), row(2, 5100, json!(0), 0)];
        assert_eq!(
            cache_rule(&log(&warm)),
            None,
            "the first two fill the cache"
        );
        let mut rows = warm.to_vec();
        rows.push(row(3, 5200, json!(0), 0));
        assert_eq!(cache_rule(&log(&rows)), None, "one miss");
        rows.push(row(4, 5300, json!(0), 0));
        let why = cache_rule(&log(&rows)).unwrap();
        assert!(
            why.contains("2 requests in a row") && why.contains("5300"),
            "{why}"
        );
        // an endpoint that names no cache count, and prompts no provider caches
        let none: Vec<Value> = (1..9).map(|i| row(i, 5000 + i, Value::Null, 0)).collect();
        assert_eq!(cache_rule(&log(&none)), None);
        let short: Vec<Value> = (1..9).map(|i| row(i, 900 + i, json!(0), 0)).collect();
        assert_eq!(cache_rule(&log(&short)), None);
    }

    #[test]
    fn a_low_share_stops_the_test_and_a_good_one_does_not() {
        let run = |uncached: i64, read: i64| -> Vec<Value> {
            (1..8)
                .map(|i| row(i, uncached + i, json!(read), 0))
                .collect()
        };
        assert_eq!(cache_rule(&log(&run(1000, 9000))), None);
        let why = cache_rule(&log(&run(8000, 2000))).unwrap();
        assert!(
            why.contains("20%") && why.contains("over 3 requests"),
            "{why}"
        );
        // a chat that reads long replies: each prompt twice the one before, all of that cached
        let grows: Vec<Value> = (1..8)
            .map(|i| row(i, 2500 << i, json!(2500 << i), 0))
            .collect();
        assert_eq!(cache_rule(&log(&grows)), None);
        let cold: Vec<Value> = (1..8).map(|i| row(i, 5000 << i, json!(500), 0)).collect();
        assert!(cache_rule(&log(&cold)).is_some());
    }

    #[test]
    fn a_fold_is_passed_over_and_waste_between_folds_is_not() {
        // every other request folds and reads nothing, the ones between read all but the new
        let rows: Vec<Value> = (1..13)
            .map(|i| match i % 2 {
                0 => row(i, 9000 + i, json!(0), i),
                _ => row(i, 300, json!(9000 + i), i - 1),
            })
            .collect();
        assert_eq!(cache_rule(&log(&rows)), None);
        // the same folds, and the requests between them read nothing either
        let rows: Vec<Value> = (1..13).map(|i| row(i, 9000 + i, json!(0), i / 3)).collect();
        assert!(cache_rule(&log(&rows)).is_some());
    }

    #[test]
    fn a_chat_that_begins_again_warms_up_again() {
        let one = log(&[row(1, 5000, json!(0), 0), row(2, 5100, json!(0), 0)]);
        assert_eq!(cache_rule(&format!("{one}\n{one}\n{one}")), None);
    }

    #[test]
    fn a_budget_is_two_counts_of_tokens() {
        let b = |s: &str| s.parse::<Budget>();
        assert_eq!(
            b("300k/2M"),
            Ok(Budget {
                test: 300_000,
                run: 2_000_000
            })
        );
        assert_eq!(b("5/6"), Ok(Budget { test: 5, run: 6 }));
        for bad in ["", "3M", "3M/", "x/2", "0/5", "-1/5", "M/M"] {
            assert!(b(bad).unwrap_err().contains("TEST/RUN"), "{bad}");
        }
    }

    #[test]
    fn the_budget_of_a_test_and_of_the_run() {
        let used_line = |n: i64| {
            let reply = json!({"requests": 1, "input_tokens": n - 30, "cache_read_tokens": 20, "output_tokens": 10});
            usage::line("p", &reply)
        };
        let logs = |a: i64, b: i64| {
            vec![
                ("t.a".to_string(), used_line(a)),
                ("t.b".to_string(), used_line(b)),
            ]
        };
        let budget = Budget {
            test: 100,
            run: 150,
        };
        assert_eq!(over(&logs(70, 80), budget), None);
        let (name, why) = over(&logs(70, 101), budget).unwrap();
        assert_eq!(name, "t.b");
        assert!(
            why.contains("101 tokens") && why.contains("the test's budget of 100"),
            "{why}"
        );
        let (name, why) = over(&logs(90, 80), budget).unwrap();
        assert_eq!(name, "t.a", "the one that used the most");
        assert!(why.contains("170 tokens used by the run"), "{why}");
        assert_eq!(over(&[], budget), None);
        // the requests since the provider's last count are counted too
        let rows = log(&[row(1, 5000, json!(0), 0), row(2, 100, json!(5000), 0)]);
        assert_eq!(used(&format!("{rows}\n{}", used_line(60))), 5007 + 5107);
        assert_eq!(used(&format!("{rows}\n{}", used_line(20_000))), 20_000);
    }
}
