//! THE REPEAT CHECK (#1192): an answer that repeats itself is cut before it burns its
//! whole `max_tokens`.
//!
//! OPTIONAL, PER MODEL, OFF BY DEFAULT. The CHAT's record holds it (the loop is the
//! chat's behaviour; its provider only carries the request, with its own knobs, #632):
//! `repeat_check` maps a model id (matched as `prices` is) to the check's parameters, and
//! its `all_models` entry holds them for whatever model the chat runs; a model's own keys
//! override those of `all_models`. A chat whose model has neither is never checked;
//! `repeats: 0` on a model turns the check off for it. Every parameter is optional and takes its default ([`Config`]).
//!
//! THE TEST (Gemini CLI's content-loop check, read 2026-12-16): a `chunk_chars` stretch of
//! the answer's prose seen `repeats` times, on average at most `max_gap_chars` apart, with
//! at most `max_distinct_gaps` different stretches between the occurrences. Only the last
//! `window_chars` of prose are kept. Gemini's 250 and 5 miss a sentence said again in new
//! words each time (seen: one ~230-char plan sentence, reworded, 980 times); the defaults
//! here, 500 and 9, catch it in its first 2.7k characters and flagged none of 18,805 real
//! assistant answers (21.6M characters).
//!
//! SAID AGAIN: a loop too are `repeats` sentences in a row that were each already said in
//! the prose kept. A few short sentences in an ever new order make no stretch that comes
//! back often enough (seen: 21 sentences of 4 to 60 characters, 67 lines, the most repeated
//! stretch there 4 times); this cuts them at line 51 and flagged none of 9,109 answers,
//! whose longest such row was 4.
//!
//! WHAT IS NOT PROSE: a code fence and what is inside it, a table row, a list item, a
//! heading, a quote, a divider, and calls (a block of the XML twin, a line that opens with a
//! JSON call, bare or right behind a mark).
//! Repeating them is normal; each one also restarts the tracking, so a repeat never spans
//! across one.

use std::collections::HashMap;

use serde::Deserialize;
use serde_json::{Map, Value};

/// The check's parameters; each one absent takes its default.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// The length of the stretch compared (characters).
    pub chunk_chars: usize,
    /// How many times one stretch is seen before it is a loop; as many sentences in a row,
    /// each already said, are one too.
    pub repeats: usize,
    /// The largest average distance between its occurrences (characters).
    pub max_gap_chars: usize,
    /// The most different stretches between occurrences that still make a loop.
    pub max_distinct_gaps: usize,
    /// How much of the answer's prose is kept (characters).
    pub window_chars: usize,
    /// Looping answers in a row before the pass fails with an error (each one before is
    /// asked again, as a wrong call is).
    pub max_loops: usize,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            chunk_chars: 50,
            repeats: 10,
            max_gap_chars: 500,
            max_distinct_gaps: 9,
            window_chars: 5000,
            max_loops: 3,
        }
    }
}

/// The check for `model` from the chat's record `meta`: `None` when the record has no
/// `repeat_check` entry for it (the check is off), or when the entry is not a valid one.
#[must_use]
pub fn config_for(meta: &Map<String, Value>, model: &str) -> Option<Config> {
    config_in(meta.get(FIELD)?.as_object()?, model)
}

/// The chat record's field, and the `complete` argument that carries it to the stream.
pub const FIELD: &str = "repeat_check";

/// The check for `model` from a `repeat_check` map.
#[must_use]
pub fn config_in(map: &Map<String, Value>, model: &str) -> Option<Config> {
    let all = map.get(ALL_MODELS);
    let own = crate::prices::match_id(map.keys().filter(|k| *k != ALL_MODELS), model)
        .and_then(|id| map.get(id));
    if all.is_none() && own.is_none() {
        return None;
    }
    let mut merged = Map::new();
    for entry in [all, own].into_iter().flatten() {
        merged.extend(entry.as_object()?.clone());
    }
    let c: Config = serde_json::from_value(Value::Object(merged)).ok()?;
    (c.chunk_chars > 0 && c.repeats > 1 && c.window_chars >= c.chunk_chars).then_some(c)
}

/// The `repeat_check` entry that holds the parameters for every model of the provider.
pub const ALL_MODELS: &str = "all_models";

/// A loop found: the stretch and how many times it was seen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    /// The repeated stretch.
    pub chunk: String,
    /// How many times it was seen in the window.
    pub seen: usize,
}

/// One answer's check, fed its text as it streams.
#[derive(Debug)]
pub struct Check {
    cfg: Config,
    /// The partial line still to come whole.
    line: String,
    /// Inside a code fence.
    in_fence: bool,
    /// Inside one of our XML twin's calls.
    in_call: bool,
    /// The prose kept, and the absolute position of its first character.
    prose: Vec<char>,
    base: usize,
    /// Every chunk's absolute positions.
    seen: HashMap<String, Vec<usize>>,
    /// Every sentence's absolute positions.
    said: HashMap<String, Vec<usize>>,
    /// How many of the last sentences, in a row, were already said.
    again: usize,
    /// The next absolute position to read a chunk at.
    next: usize,
}

impl Check {
    /// A check with these parameters, nothing seen yet.
    #[must_use]
    pub fn new(cfg: Config) -> Self {
        Self {
            cfg,
            line: String::new(),
            in_fence: false,
            in_call: false,
            prose: Vec::new(),
            base: 0,
            seen: HashMap::new(),
            said: HashMap::new(),
            again: 0,
            next: 0,
        }
    }

    /// Feed a piece of the answer: a loop it completes, if any.
    pub fn feed(&mut self, text: &str) -> Option<Hit> {
        self.line.push_str(text);
        while let Some(i) = self.line.find('\n') {
            let whole: String = self.line.drain(..=i).collect();
            if let Some(hit) = self.take_long(whole) {
                return Some(hit);
            }
        }
        // a line still coming, longer than the window: its whole pieces are read now
        let n = self.cfg.window_chars;
        while let Some((at, _)) = self.line.char_indices().nth(n) {
            let piece: String = self.line.drain(..at).collect();
            if let Some(hit) = self.take_line(&piece) {
                return Some(hit);
            }
        }
        None
    }

    /// A line read in pieces of exactly `window_chars` from its start, the rest last: the
    /// same pieces whether it came whole or a token at a time.
    fn take_long(&mut self, mut line: String) -> Option<Hit> {
        let n = self.cfg.window_chars;
        while let Some((at, _)) = line.char_indices().nth(n) {
            let piece: String = line.drain(..at).collect();
            if let Some(hit) = self.take_line(&piece) {
                return Some(hit);
            }
        }
        self.take_line(&line)
    }

    /// The answer ended: its last line, unfinished, is read too.
    pub fn finish(&mut self) -> Option<Hit> {
        let rest = std::mem::take(&mut self.line);
        if rest.is_empty() {
            return None;
        }
        self.take_long(rest)
    }

    fn take_line(&mut self, line: &str) -> Option<Hit> {
        let t = line.trim();
        if t.starts_with("```") {
            self.in_fence = !self.in_fence;
            self.reset();
            return None;
        }
        if self.in_fence {
            return None;
        }
        let g = crate::grammar::Grammar::shipped();
        let close = g.call_close();
        // the opener without its attribute: the first word of the grammar's call opener
        let open = g.call_open().split_whitespace().next().unwrap_or_default();
        if t.starts_with(open) {
            self.in_call = !t.contains(close);
            self.reset();
            return None;
        }
        if self.in_call {
            if t.contains(close) {
                self.in_call = false;
            }
            return None;
        }
        if structural(t) {
            self.reset();
            return None;
        }
        let from = self.base + self.prose.len();
        self.prose.extend(line.chars());
        self.trim();
        self.scan().or_else(|| self.said_again(line, from))
    }

    /// Restart the tracking: what came before is not compared with what follows.
    fn reset(&mut self) {
        self.base += self.prose.len();
        self.prose.clear();
        self.seen.clear();
        self.said.clear();
        self.again = 0;
        self.next = self.base;
    }

    fn trim(&mut self) {
        let over = self.prose.len().saturating_sub(self.cfg.window_chars);
        if over == 0 {
            return;
        }
        self.prose.drain(..over);
        self.base += over;
        let base = self.base;
        for map in [&mut self.seen, &mut self.said] {
            map.retain(|_, at| {
                at.retain(|&p| p >= base);
                !at.is_empty()
            });
        }
        self.next = self.next.max(base);
    }

    fn scan(&mut self) -> Option<Hit> {
        let n = self.cfg.chunk_chars;
        while self.next + n <= self.base + self.prose.len() {
            let at = self.next;
            self.next += 1;
            let from = at - self.base;
            let chunk: String = self.prose[from..from + n].iter().collect();
            if chunk.trim().is_empty() {
                continue;
            }
            let at_list = self.seen.entry(chunk.clone()).or_default();
            at_list.push(at);
            if at_list.len() < self.cfg.repeats {
                continue;
            }
            let recent: Vec<usize> = at_list[at_list.len() - self.cfg.repeats..].to_vec();
            let span = recent[recent.len() - 1] - recent[0];
            if span / (recent.len() - 1) > self.cfg.max_gap_chars {
                continue;
            }
            let gaps: std::collections::HashSet<String> = recent
                .windows(2)
                .map(|w| {
                    self.prose[w[0] - self.base..w[1] - self.base]
                        .iter()
                        .collect()
                })
                .collect();
            if gaps.len() > self.cfg.max_distinct_gaps {
                continue;
            }
            return Some(Hit {
                chunk,
                seen: at_list.len(),
            });
        }
        None
    }

    /// The sentences of `line`, which starts at the absolute position `at`: the loop they
    /// complete, named by the one of the row said most.
    fn said_again(&mut self, line: &str, at: usize) -> Option<Hit> {
        for s in sentences(line) {
            let times = self.said.entry(s.to_string()).or_default();
            self.again = if times.is_empty() { 0 } else { self.again + 1 };
            times.push(at);
            if self.again >= self.cfg.repeats {
                let (chunk, times) = self.said.iter().max_by_key(|(s, at)| (at.len(), *s))?;
                return Some(Hit {
                    chunk: chunk.clone(),
                    seen: times.len(),
                });
            }
        }
        None
    }
}

/// The sentences of a line: one ends at `.` `!` `?` `…` or `:` with white space behind it.
fn sentences(line: &str) -> Vec<&str> {
    let (mut out, mut from, mut last) = (Vec::new(), 0, ' ');
    for (i, c) in line.char_indices() {
        if c.is_whitespace() && ".!?…:".contains(last) {
            out.push(line[from..i].trim());
            from = i;
        }
        last = c;
    }
    out.push(line[from..].trim());
    out.retain(|s| !s.is_empty());
    out
}

/// The check of a whole answer: the loop it holds, if any.
#[must_use]
pub fn settle(text: &str, cfg: &Config) -> Option<Hit> {
    let mut c = Check::new(cfg.clone());
    c.feed(text).or_else(|| c.finish())
}

/// A line whose repeating is normal: a table row, a list item, a heading, a quote, a
/// divider, a JSON call, with or without the mark a model's own form opens it with.
fn structural(t: &str) -> bool {
    let list = t.starts_with("- ")
        || t.starts_with("* ")
        || t.starts_with("+ ")
        || t.split_once(". ")
            .is_some_and(|(n, _)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
    let divider = !t.is_empty()
        && t.chars()
            .all(|c| "-_=*+".contains(c) || ('\u{2500}'..='\u{257F}').contains(&c));
    t.starts_with('|')
        || list
        || t.starts_with('#')
        || t.starts_with('>')
        || divider
        || t.find("{\"name\"")
            .is_some_and(|i| i <= MARK && !t[..i].contains(|c: char| c.is_whitespace() || c == '{'))
}

/// The longest mark read before a JSON call (bytes).
const MARK: usize = 40;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn run(text: &str) -> Option<Hit> {
        let mut c = Check::new(Config::default());
        // fed in small pieces, as a stream comes
        let chars: Vec<char> = text.chars().collect();
        chars
            .chunks(7)
            .find_map(|p| c.feed(&p.iter().collect::<String>()))
    }

    /// A short line said again and again is a loop.
    #[test]
    fn a_repeated_line_is_caught() {
        let text =
            "I'll set up the scheduler first.\n\n".to_string() + &"I'll call.\n\n".repeat(40);
        let hit = run(&text).expect("a loop");
        assert!(hit.chunk.contains("I'll call."), "{hit:?}");
    }

    /// Many calls to one agent are work, behind whatever mark a model's form opens them with; the
    /// mark alone, again and again, is a loop.
    #[test]
    fn marked_calls_are_no_loop_and_their_mark_alone_is_one() {
        for mark in ["", "<call>", "<call=", "[CALLS]"] {
            let calls: String = (0..40)
                .map(|n| {
                    format!(
                        "{mark}{{\"name\":\"send\",\"arguments\":{{\"routing\":{{\"target_id\":\"files\"}},\"payload\":{{\"type\":\"read\",\"path\":\"{n}\"}}}}}}\n"
                    )
                })
                .collect();
            assert_eq!(run(&calls), None, "{mark}");
            let bare = format!("{mark}\n").repeat(200);
            assert_eq!(run(&bare).is_some(), !mark.is_empty(), "{mark}");
        }
    }

    /// A sentence said again, worded a little differently each time, is a loop when long
    /// stretches of it repeat close together.
    #[test]
    fn a_reworded_sentence_said_again_is_caught() {
        let a = "I'll create the scheduler first, then fix `muler.py`, delegate `adder.py`, and verify the committed tree is clean.\n";
        let b = "I'm creating the scheduler now, then fix `muler.py`, delegate `adder.py`, and verify the committed tree is clean.\n";
        assert!(run(&[a, b].repeat(12).concat()).is_some());
    }

    /// A few short sentences in an ever new order, no stretch of them said often enough: a
    /// loop once ten in a row were each already said.
    #[test]
    fn short_sentences_said_again_in_any_order_are_caught() {
        let said = [
            "I'll send a short note and the calls.",
            "I have enough to respond and will proceed now.",
            "I'll do it.",
            "I'll respond now.",
            "Yes.",
            "I'll make the call.",
            "I'm done.",
            "I'll now output.",
            "I'll proceed.",
            "I'm ready.",
            "Okay.",
            "I'm calling.",
            "I'll finalize.",
            "I'll call.",
            "I'm now responding.",
            "Done.",
            "I'll output.",
            "I'll now call.",
            "I'll do it now.",
            "I'll respond.",
            "I'm now calling.",
        ];
        // each letter is one of them, `A` the first
        let order = "ABCDEFGHIJCKLMHJNGEIKOLPBEQKRPILSJTMEQKPUJIBNEHPKLSJBEPNBJIHLKPEBMJ";
        let text = |lines: usize| -> String {
            order[..lines]
                .bytes()
                .map(|c| format!("{}\n", said[usize::from(c - b'A')]))
                .collect()
        };
        assert_eq!(run(&text(50)), None);
        let hit = run(&text(51)).expect("a loop");
        assert!(
            said.contains(&hit.chunk.as_str()) && hit.seen > 2,
            "{hit:?}"
        );
        assert_eq!(settle(&text(order.len()), &Config::default()), Some(hit));
    }

    /// A sentence not said before breaks the row; what stands on the two sides of a call is
    /// not compared.
    #[test]
    fn a_new_sentence_or_a_call_starts_the_row_again() {
        let points =
            |n: usize| -> String { (0..n).map(|i| format!("Point {i} holds.\n")).collect() };
        let twice = points(9) + &points(9) + "One more is new.\n" + &points(9);
        assert_eq!(run(&twice), None);
        assert!(run(&(twice + "One more is new.\n")).is_some());
        let call = crate::dialect::written::send(crate::dialect::XML_ID, "x", json!({}));
        assert_eq!(
            run(&format!("I'll read the next one.\n{call}\n").repeat(20)),
            None
        );
    }

    #[test]
    fn a_sentence_ends_at_its_mark_with_white_space_behind_it() {
        assert_eq!(
            sentences("v1.2 is out: yes… and no! Really?\tSee a.rs\n"),
            ["v1.2 is out:", "yes…", "and no!", "Really?", "See a.rs"]
        );
        assert!(sentences(" \n").is_empty());
    }

    /// Ordinary prose, a list whose items share a prefix, code and our calls are not loops.
    #[test]
    fn lists_code_and_calls_are_not_loops() {
        let list: String = (0..30)
            .map(|i| format!("- I'll check file number {i} for the bug.\n"))
            .collect();
        assert_eq!(run(&list), None, "list items");
        let prefixed: String = (0..30)
            .map(|i| format!("Step {i}: I'll check the file named part_{i}.py next.\n"))
            .collect();
        assert_eq!(run(&prefixed), None, "lines sharing a prefix");
        let code = "```\n".to_string() + &"assert add(1, 2) == 3\n".repeat(40) + "```\n";
        assert_eq!(run(&code), None, "code");
        let call = crate::dialect::written::send(crate::dialect::XML_ID, "x", json!({})) + "\n";
        assert_eq!(run(&call.repeat(20)), None, "calls");
        let json_call = "{\"name\":\"send\",\"arguments\":{\"routing\":{\"target_id\":\"x\"}}}\n";
        assert_eq!(run(&json_call.repeat(20)), None, "json calls");
        let prose =
            "The adder subtracts where it should add. The muler adds where it should multiply. \
                     Both are one-line fixes, and the test checks each function on two inputs.\n";
        assert_eq!(run(prose), None, "prose");
    }

    /// A line longer than the window gets the same verdict streamed or whole (the settle
    /// reads it whole).
    #[test]
    fn a_long_line_reads_the_same_streamed_or_whole() {
        let line = "I'll call now. ".repeat(800) + "\n";
        let whole = settle(&line, &Config::default());
        let streamed = run(&line);
        assert_eq!(
            whole.is_some(),
            streamed.is_some(),
            "{whole:?} vs {streamed:?}"
        );
        assert!(whole.is_some());
    }

    /// One line that never ends is read as it grows.
    #[test]
    fn a_loop_with_no_new_line_is_caught() {
        assert!(run(&"I'll call now. ".repeat(500)).is_some());
    }

    /// The check is off unless the provider's record names the model; its keys default.
    #[test]
    fn the_config_is_per_model_and_off_by_default() {
        let meta = |v: Value| v.as_object().unwrap().clone();
        assert_eq!(config_for(&meta(json!({})), "m"), None, "no map");
        assert_eq!(
            config_for(&meta(json!({"repeat_check": {"other": {}}})), "m"),
            None,
            "another model"
        );
        assert_eq!(
            config_for(&meta(json!({"repeat_check": {"m": {}}})), "m"),
            Some(Config::default())
        );
        let c = config_for(
            &meta(json!({"repeat_check": {"m": {"repeats": 4, "window_chars": 900}}})),
            "m",
        )
        .unwrap();
        assert_eq!((c.repeats, c.window_chars, c.chunk_chars), (4, 900, 50));
        assert_eq!(
            config_for(&meta(json!({"repeat_check": {"m": {"bogus": 1}}})), "m"),
            None,
            "unknown key"
        );
        assert_eq!(
            config_for(
                &meta(json!({"repeat_check": {"m": {"window_chars": 0}}})),
                "m"
            ),
            None,
            "a window smaller than a chunk"
        );
        let both = meta(
            json!({"repeat_check": {"all_models": {"repeats": 6, "chunk_chars": 40}, "m": {"repeats": 4}}}),
        );
        let c = config_for(&both, "m").unwrap();
        assert_eq!(
            (c.repeats, c.chunk_chars),
            (4, 40),
            "the model's keys override all_models"
        );
        assert_eq!(
            config_for(&both, "other").map(|c| c.repeats),
            Some(6),
            "all_models covers every model"
        );
        let off = meta(json!({"repeat_check": {"all_models": {}, "m": {"repeats": 0}}}));
        assert_eq!(config_for(&off, "m"), None, "repeats 0 turns one model off");
    }
}
