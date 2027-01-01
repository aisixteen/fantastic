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
//! RIGHT AFTER ITSELF (#1363): a loop too is the same sentence [`IN_A_ROW`] times with nothing
//! between (owner, 2026-12-25: in those 9,109 answers one came at most twice so). A sentence
//! holds a letter: rows of numbers or of brackets are none.
//!
//! WHAT IS NOT PROSE: a code fence and what is inside it, a table row, a list item, a
//! heading, a quote, a divider, and calls (a block of the XML twin, a line that opens with a
//! JSON call, bare or right behind a mark).
//! Repeating them is normal; each one also restarts the tracking, so a repeat never spans
//! across one. What a call that opens its line carries (a table, a file) is the call's to its
//! own end, however long the line is.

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
    /// each already said, are one too. The same sentence right after itself is one at the 4th
    /// time, or here if this is less.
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

/// The same sentence this many times with nothing between is a loop.
pub(crate) const IN_A_ROW: usize = 4;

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
    /// The start of that line was read: the rest of it is no new line.
    inside: bool,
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
    /// The last sentence, and how many times it came with nothing between.
    row: (String, usize),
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
            inside: false,
            in_fence: false,
            in_call: false,
            prose: Vec::new(),
            base: 0,
            seen: HashMap::new(),
            said: HashMap::new(),
            again: 0,
            row: (String::new(), 0),
            next: 0,
        }
    }

    /// Feed a piece of the answer: a loop it completes, if any.
    pub fn feed(&mut self, text: &str) -> Option<Hit> {
        // no line end stands in what is kept
        let mut from = self.line.len();
        self.line.push_str(text);
        while let Some(i) = self.line[from..].find('\n') {
            let whole: String = self.line.drain(..=from + i).collect();
            from = 0;
            if let Some(hit) = self.take_whole(whole) {
                return Some(hit);
            }
        }
        let mut coming = std::mem::take(&mut self.line);
        let hit = self.take_pieces(&mut coming);
        self.line = coming;
        hit
    }

    /// The answer ended: its last line, unfinished, is read too.
    pub fn finish(&mut self) -> Option<Hit> {
        let rest = std::mem::take(&mut self.line);
        if rest.is_empty() {
            return None;
        }
        self.take_whole(rest)
    }

    /// A line that came to its end: its whole pieces, then the rest of it.
    fn take_whole(&mut self, mut line: String) -> Option<Hit> {
        let hit = self
            .take_pieces(&mut line)
            .or_else(|| self.take_line(&line));
        self.inside = false;
        hit
    }

    /// A line longer than the window is read in pieces of exactly `window_chars` from its first
    /// word, taken off `line`: the same pieces whether it came whole or a token at a time. A
    /// call it opens with that is longer than a piece is taken off whole, to its own end; one
    /// whose end is still to come stays until the line ends.
    fn take_pieces(&mut self, line: &mut String) -> Option<Hit> {
        while let Some((at, _)) = line.char_indices().nth(self.cfg.window_chars) {
            if !self.inside {
                let blank = line.len() - line.trim_start().len();
                if blank > 0 {
                    line.drain(..blank);
                    continue;
                }
                let end = self.call_end(line)?;
                if end > at {
                    line.drain(..end);
                    self.reset();
                    (self.in_call, self.inside) = (false, true);
                    continue;
                }
            }
            let piece: String = line.drain(..at).collect();
            let hit = self.take_line(&piece);
            self.inside = true;
            if hit.is_some() {
                return hit;
            }
        }
        None
    }

    /// Where the call ends that `line` opens with, or goes on with: 0 when there is none or it is
    /// broken, `None` while its end is still to come.
    fn call_end(&self, line: &str) -> Option<usize> {
        if self.in_fence || (!self.in_call && line.starts_with(FENCE)) {
            return Some(0);
        }
        if self.in_call || line.starts_with(call_opener()) {
            let close = crate::grammar::Grammar::shipped().call_close();
            return line.find(close).map(|i| i + close.len());
        }
        if !is_json_call(line) {
            return Some(0);
        }
        let from = line.find('{')?;
        let json = &line[from..];
        let mut read =
            serde_json::Deserializer::from_str(json).into_iter::<serde::de::IgnoredAny>();
        match read.next()? {
            Ok(_) => Some(from + read.byte_offset()),
            // what is wrong at the very end may be a value still coming
            Err(e) if e.is_eof() || e.column() >= json.len() => None,
            Err(_) => Some(0),
        }
    }

    /// A line, or a piece of a longer one: only its first piece tells what the line is.
    fn take_line(&mut self, line: &str) -> Option<Hit> {
        let skipped = if self.inside {
            self.in_fence
        } else {
            self.skips(line.trim())
        };
        if skipped {
            return None;
        }
        let from = self.base + self.prose.len();
        self.prose.extend(line.chars());
        self.trim();
        self.scan().or_else(|| self.said_again(line, from))
    }

    /// Whether the line `t` is no prose; a fence or a call it opens or closes is noted.
    fn skips(&mut self, t: &str) -> bool {
        let close = crate::grammar::Grammar::shipped().call_close();
        if self.in_call {
            self.in_call = !t.contains(close);
            return true;
        }
        if t.starts_with(FENCE) {
            self.in_fence = !self.in_fence;
            self.reset();
            return true;
        }
        if self.in_fence {
            return true;
        }
        if t.starts_with(call_opener()) {
            self.in_call = !t.contains(close);
            self.reset();
            return true;
        }
        if is_structural(t) {
            self.reset();
            return true;
        }
        false
    }

    /// Restart the tracking: what came before is not compared with what follows.
    fn reset(&mut self) {
        self.base += self.prose.len();
        self.prose.clear();
        self.seen.clear();
        self.said.clear();
        self.again = 0;
        self.row = (String::new(), 0);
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
            if self.row.0 == s {
                self.row.1 += 1;
            } else {
                self.row = (s.to_string(), 1);
            }
            if self.row.1 >= IN_A_ROW.min(self.cfg.repeats) && has_letter(s) {
                return Some(Hit {
                    chunk: s.to_string(),
                    seen: self.row.1,
                });
            }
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

/// Whether `s` holds a letter: a line of numbers or of brackets alone says nothing.
fn has_letter(s: &str) -> bool {
    s.contains(char::is_alphabetic)
}

/// The sentences of `prose` (an answer's text, its calls taken out), as the check reads them:
/// none from a code fence, a table, a list, a heading or a quote.
pub(crate) fn said(prose: &str) -> Vec<&str> {
    let mut c = Check::new(Config::default());
    prose
        .lines()
        .filter(|line| !c.skips(line.trim()))
        .flat_map(sentences)
        .filter(|s| has_letter(s))
        .collect()
}

/// The check of a whole answer: the loop it holds, if any.
#[must_use]
pub fn settle(text: &str, cfg: &Config) -> Option<Hit> {
    let mut c = Check::new(cfg.clone());
    c.feed(text).or_else(|| c.finish())
}

/// What opens and closes a code fence.
const FENCE: &str = "```";

/// What opens a call of the XML twin, without its attribute: the opener's first word.
fn call_opener() -> &'static str {
    let open = crate::grammar::Grammar::shipped().call_open();
    open.split_whitespace().next().unwrap_or_default()
}

/// A line whose repeating is normal: a table row, a list item, a heading, a quote, a
/// divider, a JSON call.
fn is_structural(t: &str) -> bool {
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
        || is_json_call(t)
}

/// A line that opens with a JSON call, with or without the mark a model's own form opens it
/// with.
fn is_json_call(t: &str) -> bool {
    t.find("{\"name\"")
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
                        "{mark}{{\"name\":\"send\",\"arguments\":{{\"routing\":{{\"target_id\":\"files\"}},\"type\":\"read\",\"path\":\"{n}\"}}}}\n"
                    )
                })
                .collect();
            assert_eq!(run(&calls), None, "{mark}");
            let bare = format!("{mark}\n").repeat(200);
            assert_eq!(run(&bare).is_some(), !mark.is_empty(), "{mark}");
        }
    }

    /// THE SAME SENTENCE RIGHT AFTER ITSELF (#1363) is a loop at the 4th time, on one line or on
    /// its own lines, streamed or read whole; three times is none.
    #[test]
    fn a_sentence_right_after_itself_is_a_loop_at_the_fourth_time() {
        let s = "I will read the notes and then write the report.";
        for between in [" ", "\n", "\n\n"] {
            let text = |n: usize| format!("First.{between}{}", vec![s; n].join(between));
            assert_eq!(both(&text(3)), None, "{between:?}");
            for n in [4, 7, 9] {
                let hit = both(&text(n)).expect("a loop");
                assert_eq!((hit.chunk.as_str(), hit.seen), (s, 4), "{n} {between:?}");
            }
        }
    }

    /// What stands between starts the count again: another sentence, a call, a list. Lines with no
    /// letter (numbers, brackets) are no sentence; a smaller `repeats` is the count.
    #[test]
    fn what_stands_between_starts_the_count_again() {
        let s = "It is ready.\n";
        let call = crate::dialect::written::send(crate::dialect::XML_ID, "x", json!({}));
        for between in ["The next one.\n", "- an item\n", &format!("{call}\n")] {
            let text = format!("{}{between}{}", s.repeat(3), s.repeat(3));
            assert_eq!(both(&text), None, "{between}");
        }
        for row in ["0 0 0 1\n", "}\n", "  )\n", "3.14\n"] {
            assert_eq!(both(&row.repeat(9)), None, "{row}");
        }
        let twice = Config {
            repeats: 2,
            ..Config::default()
        };
        assert_eq!(settle(&s.repeat(2), &twice).map(|h| h.seen), Some(2));
    }

    /// The sentences an answer says, for the check from answer to answer.
    #[test]
    fn what_an_answer_says_is_its_prose() {
        let text = "I'll look. Then I'll write.\n- a point\n```\ncode here\n```\n12 34\n| a | b |\nDone now.\n";
        assert_eq!(said(text), ["I'll look.", "Then I'll write.", "Done now."]);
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

    /// One intent announced in ever new words, no call behind it: cut by the stretch its lines
    /// share, sooner with fewer `repeats`.
    #[test]
    fn an_intent_announced_in_ever_new_words_is_caught() {
        let lines = [
            "I'll resume the task and check its current state first, then go on.",
            "I'll resume by checking the current state and then complete the remaining work.",
            "I'll resume the task and check its actual state before continuing.",
            "I'll resume the task and finish the remaining work.",
        ];
        let said = |n: usize| -> String {
            (0..n)
                .map(|i| format!("{}\n\n", lines[if i % 2 == 0 { 0 } else { 1 + i / 2 % 3 }]))
                .collect()
        };
        let six = Config {
            repeats: 6,
            ..Config::default()
        };
        // the first line comes at every odd place, its 6th time at line 11; ten lines in a row
        // were each already said at line 16
        assert_eq!(settle(&said(10), &six), None);
        assert!(settle(&said(11), &six).is_some());
        assert_eq!(settle(&said(15), &Config::default()), None);
        assert!(settle(&said(16), &Config::default()).is_some());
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

    /// `text` streamed in blocks, and read whole: one verdict.
    fn both(text: &str) -> Option<Hit> {
        let whole = settle(text, &Config::default());
        let mut c = Check::new(Config::default());
        let chars: Vec<char> = text.chars().collect();
        let streamed = chars
            .chunks(700)
            .find_map(|p| c.feed(&p.iter().collect::<String>()))
            .or_else(|| c.finish());
        assert_eq!(
            whole.is_some(),
            streamed.is_some(),
            "{whole:?} {streamed:?}"
        );
        whole
    }

    /// The answer's line in every form that opens it with our JSON, bare or behind a mark.
    fn one_line_calls(payload: &serde_json::Value) -> Vec<String> {
        let calls: Vec<String> = crate::dialect::ids()
            .into_iter()
            .map(|id| crate::dialect::written::send(id, "files", payload.clone()))
            .filter(|call| !call.contains('\n') && is_json_call(call))
            .collect();
        assert!(calls.len() > 1, "our own form and one behind a mark");
        calls
    }

    fn table(rows: usize) -> String {
        (0..rows)
            .map(|n| {
                format!(
                    "| Step {n} | {} files | [docs/the_one_report_of_the_project.pdf] |\n",
                    n * 13
                )
            })
            .collect()
    }

    /// A table that names one file in each row, three windows long, in a call that opens its
    /// line: the call's text is no loop. A loop behind the call is one, on its line or below it.
    #[test]
    fn what_a_call_on_one_long_line_carries_is_no_loop() {
        for call in one_line_calls(&json!({"type": "write", "path": "t.md", "bytes": table(300)})) {
            assert!(call.len() > 3 * Config::default().window_chars);
            for end in ["", "\n", "\nIt is written.\n"] {
                let text = format!("I'll write it.\n{call}{end}");
                assert_eq!(both(&text), None, "{}", &call[..60]);
            }
            for between in [" ", "\n"] {
                let looping = format!("{call}{between}{}", "I'll call now. ".repeat(800));
                assert!(both(&looping).is_some(), "{between:?} {}", &call[..60]);
            }
        }
    }

    /// Only a whole call longer than the window is taken off its line. Behind a broken one, and
    /// behind a short one, a line is read on as any is: what repeats there is a loop.
    #[test]
    fn behind_a_broken_or_a_short_call_a_long_line_is_read_on() {
        let small = one_line_calls(&json!({"type": "read", "path": "a.md"}));
        let write = one_line_calls(&json!({"type": "write", "path": "t.md", "bytes": table(74)}));
        let n = Config::default().window_chars;
        for (small, write) in small.iter().zip(&write) {
            let two = format!("{small} {write}\n");
            assert!(two.len() > n, "{}", two.len());
            assert_eq!(both(&two), None, "two calls: {}", &small[..40]);
            let looping = "I'll call now. ".repeat(1500);
            for call in [
                small.clone(),
                small.replacen("}}", "}", 1),
                small.replacen("a.md", "\\.", 1),
            ] {
                assert!(both(&format!("{call} {looping}")).is_some(), "{call}");
            }
            assert!(
                both(&format!("{small} ").repeat(400)).is_some(),
                "one call without end"
            );
        }
    }

    /// A call that is still coming is no broken one, wherever its text stands cut.
    #[test]
    fn a_call_cut_anywhere_is_still_coming() {
        let c = Check::new(Config::default());
        let call =
            "{\"name\":\"send\",\"arguments\":{\"n\":[-1.5e-3,true,null],\"t\":\"a\\u00e9\\\"b\"}}";
        let from = "{\"name\"".len();
        for cut in from..call.len() {
            assert_eq!(c.call_end(&call[..cut]), None, "{}", &call[..cut]);
        }
        assert_eq!(c.call_end(call), Some(call.len()));
        assert_eq!(c.call_end(&call.replace("true", "yes")), Some(0));
    }

    /// A call of our XML twin on one long line ends at its closer, wherever a piece of the line
    /// would end: a loop below it is caught.
    #[test]
    fn a_loop_below_a_long_call_of_the_twin_is_caught() {
        let n = Config::default().window_chars;
        for size in n - 200..n {
            let text = json!({"type": "write", "bytes": "x".repeat(size)});
            let call = crate::dialect::written::send(crate::dialect::XML_ID, "x", text);
            let call = call.replace('\n', "");
            assert!(
                both(&format!("{call}\n{}", "I'll call.\n".repeat(40))).is_some(),
                "{size}"
            );
        }
    }

    /// What a line is, is told by its start alone: in the middle of a long line a fence's
    /// mark or a list's is prose, and a loop in one long list item is a loop.
    #[test]
    fn only_a_line_start_tells_what_a_line_is() {
        let n = Config::default().window_chars;
        let mut x = 7u32;
        let first: String = (0..n)
            .map(|_| {
                x = x.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                char::from(b'a' + (x >> 16) as u8 % 26)
            })
            .collect();
        assert_eq!(both(&first), None);
        for mark in ["```", "- ", "| ", "> "] {
            let line = format!("{first}{mark}{}", "I'll call now. ".repeat(30));
            assert!(both(&line).is_some(), "{mark}");
        }
        for start in ["- ", "```\nmake\n``` "] {
            let line = format!("{start}{}", "I'll call now. ".repeat(800));
            assert!(both(&line).is_some(), "{start}");
        }
        let code = format!("```\n{}\n```\n", "make | ``` make ".repeat(800));
        assert_eq!(both(&code), None);
        // a fence opens code whatever stands behind it on its line, a long call too
        for call in one_line_calls(&json!({"type": "write", "path": "t.md", "bytes": table(250)})) {
            let text = format!("```{call}\n```\n{}", "I'll call now.\n".repeat(400));
            assert!(both(&text).is_some(), "{}", &call[..40]);
        }
        let call = &one_line_calls(&json!({"type": "write", "bytes": table(300)}))[0];
        assert_eq!(both(&format!("{}{call}\n", " ".repeat(n + 1))), None);
    }

    /// A line in a call of our XML twin that opens a fence is the call's: a loop below the call
    /// is caught.
    #[test]
    fn a_fence_in_a_call_opens_no_code() {
        let text = json!({"type": "write", "bytes": "Run it:\n```\nmake\n"});
        let call = crate::dialect::written::send(crate::dialect::XML_ID, "x", text);
        assert!(call.contains("\n```\n"), "{call}");
        assert!(both(&format!("{call}\n{}", "I'll call.\n".repeat(40))).is_some());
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
