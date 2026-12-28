//! THE INPUT LINE, and the two palettes that hang off it.
//!
//! One honest thing this must never hide: a second message sent while a pass holds
//! the backend's lock is QUEUED, not an interrupt. It is linked to the running
//! pass and it does not steer it. The composer says so in the hint, because a
//! human who believes they interrupted a model and did not has been lied to by
//! their tool.
//!
//! `@` opens the agent palette, `/` the verb palette. Verbs come from the selected
//! agent's own reflect, so the palette is correct for an agent written after this
//! binary was compiled.

use unicode_width::UnicodeWidthStr;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// A line to the selected agent: plain text, or a verb call when it starts with `/`.
    Message,
    /// No act path exists (the human's own agent is not installed), so the
    /// composer refuses input and says why rather than dropping keystrokes.
    Locked,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Palette {
    None,
    /// Choosing an agent to address.
    Agents {
        query: String,
        sel: usize,
    },
    /// Choosing a verb on the selected agent.
    Verbs {
        query: String,
        sel: usize,
    },
}

#[derive(Debug)]
pub struct Composer {
    pub mode: Mode,
    pub text: String,
    /// A BYTE index into `text`, always on a char boundary.
    pub caret: usize,
    pub history: Vec<String>,
    /// How far back through history the human has walked; zero is the live line.
    pub recall: usize,
    pub palette: Palette,
    /// The row this message will answer, if the human picked one. Answering is an
    /// ordinary send with `re`; there is no answer verb, because nothing was
    /// parked.
    pub re: Option<fantastic_host::model::RowId>,
}

impl Default for Composer {
    fn default() -> Self {
        Self {
            mode: Mode::Message,
            text: String::new(),
            caret: 0,
            history: Vec::new(),
            recall: 0,
            palette: Palette::None,
            re: None,
        }
    }
}

/// What one agent's composer held when the person selected another (#1251 step 3): the
/// unsent line, its caret, the row it answers and its mode. The history stays shared.
#[derive(Debug, Clone, PartialEq)]
pub struct Draft {
    text: String,
    caret: usize,
    re: Option<fantastic_host::model::RowId>,
    mode: Mode,
}

impl Composer {
    /// Take the unsent line out (the composer is then empty); `None` when it held nothing
    /// worth keeping. A locked composer keeps its lock and gives no draft.
    pub fn stash(&mut self) -> Option<Draft> {
        self.palette = Palette::None;
        self.recall = 0;
        if self.mode == Mode::Locked {
            return None;
        }
        let d = Draft {
            text: std::mem::take(&mut self.text),
            caret: std::mem::take(&mut self.caret),
            re: self.re.take(),
            mode: std::mem::replace(&mut self.mode, Mode::Message),
        };
        (!d.text.is_empty() || d.re.is_some() || d.mode != Mode::Message).then_some(d)
    }

    /// File a held line in the shared history without touching the live one (an empty
    /// line is not history), so Up brings it back.
    pub fn keep_in_history(&mut self, d: Draft) {
        let t = d.text.trim();
        if !t.is_empty() && self.history.last().map(String::as_str) != Some(t) {
            self.history.push(t.to_string());
        }
    }

    /// Put a stashed line back; a locked composer stays locked and empty.
    pub fn restore(&mut self, d: Draft) {
        if self.mode == Mode::Locked {
            return;
        }
        self.text = d.text;
        self.caret = d.caret.min(self.text.len());
        self.re = d.re;
        self.mode = d.mode;
        self.palette = Palette::None;
        self.recall = 0;
    }

    pub fn insert(&mut self, c: char) {
        self.text.insert(self.caret, c);
        self.caret += c.len_utf8();
        // A PALETTE IS A COMPLETION FOR THE TOKEN BEING TYPED, so typing narrows
        // it and a space ENDS it. Without that the palette stayed open over a
        // finished line and swallowed the Enter that meant "send" — measured
        // 2026-09-13: `/start command=pwd` became `/reflect` on Enter.
        if self.palette != Palette::None {
            if c.is_whitespace() {
                self.palette = Palette::None;
            } else {
                self.query_push(c);
            }
            return;
        }
        self.open_palette_if_triggered(c);
    }

    fn query_push(&mut self, c: char) {
        match &mut self.palette {
            Palette::Agents { query, sel } | Palette::Verbs { query, sel } => {
                query.push(c);
                // The list just changed under the cursor, so start from the top
                // rather than pointing at whatever happens to be at the old index.
                *sel = 0;
            }
            Palette::None => {}
        }
    }

    fn query_pop(&mut self) {
        let empty = match &mut self.palette {
            Palette::Agents { query, sel } | Palette::Verbs { query, sel } => {
                query.pop();
                *sel = 0;
                query.is_empty()
            }
            Palette::None => return,
        };
        // Backspacing past the trigger closes it: the token it was completing is
        // gone.
        if empty && !self.text[..self.caret].ends_with(['@', '/']) {
            self.palette = Palette::None;
        }
    }

    /// Move the palette cursor. `len` is how many options are currently listed,
    /// which only the caller knows.
    pub fn palette_move(&mut self, d: isize, len: usize) {
        if len == 0 {
            return;
        }
        if let Palette::Agents { sel, .. } | Palette::Verbs { sel, .. } = &mut self.palette {
            let next = (*sel as isize + d).rem_euclid(len as isize) as usize;
            *sel = next;
        }
    }

    pub fn insert_str(&mut self, s: &str) {
        // A paste is text, never a trigger: pasting a line containing `@` must not
        // open a palette in the middle of the paste.
        self.text.insert_str(self.caret, s);
        self.caret += s.len();
    }

    fn open_palette_if_triggered(&mut self, c: char) {
        // Only at the start of a word, so an email address or a path does not
        // spring a palette.
        let at_word_start = self.text[..self.caret - c.len_utf8()]
            .chars()
            .next_back()
            .map(|p| p.is_whitespace())
            .unwrap_or(true);
        if !at_word_start {
            return;
        }
        match c {
            '@' => {
                self.palette = Palette::Agents {
                    query: String::new(),
                    sel: 0,
                }
            }
            '/' => {
                self.palette = Palette::Verbs {
                    query: String::new(),
                    sel: 0,
                }
            }
            _ => {}
        }
    }

    pub fn backspace(&mut self) {
        if self.caret == 0 {
            return;
        }
        let prev = self.text[..self.caret]
            .chars()
            .next_back()
            .map(char::len_utf8)
            .unwrap_or(1);
        self.caret -= prev;
        self.text.remove(self.caret);
        if self.palette != Palette::None {
            self.query_pop();
        }
    }

    pub fn delete(&mut self) {
        if self.caret < self.text.len() {
            self.text.remove(self.caret);
        }
    }

    pub fn left(&mut self) {
        if let Some(c) = self.text[..self.caret].chars().next_back() {
            self.caret -= c.len_utf8();
        }
    }

    pub fn right(&mut self) {
        if let Some(c) = self.text[self.caret..].chars().next() {
            self.caret += c.len_utf8();
        }
    }

    pub fn home(&mut self) {
        self.caret = 0;
    }

    pub fn end(&mut self) {
        self.caret = self.text.len();
    }

    /// Ctrl-U: the whole line goes, and the palette that was completing a word of it.
    pub fn kill_line(&mut self) {
        self.text.clear();
        self.caret = 0;
        self.palette = Palette::None;
    }

    /// Ctrl-W: back over one word, whitespace-delimited.
    pub fn kill_word(&mut self) {
        let head = &self.text[..self.caret];
        let trimmed = head.trim_end();
        let cut = trimmed
            .rfind(char::is_whitespace)
            .map(|i| i + 1)
            .unwrap_or(0);
        self.text.replace_range(cut..self.caret, "");
        self.caret = cut;
        // a palette completes the word being typed: with the word cut it has nothing left
        self.palette = Palette::None;
    }

    /// Take the line and file it in history. An empty line is not history.
    pub fn take(&mut self) -> Option<String> {
        let t = self.text.trim().to_string();
        if t.is_empty() {
            return None;
        }
        if self.history.last().map(String::as_str) != Some(t.as_str()) {
            self.history.push(t.clone());
        }
        self.text.clear();
        self.caret = 0;
        self.recall = 0;
        self.palette = Palette::None;
        Some(t)
    }

    pub fn recall_back(&mut self) {
        if self.recall < self.history.len() {
            self.recall += 1;
            self.load_recall();
        }
    }

    pub fn recall_forward(&mut self) {
        if self.recall > 0 {
            self.recall -= 1;
            self.load_recall();
        }
    }

    fn load_recall(&mut self) {
        self.text = if self.recall == 0 {
            String::new()
        } else {
            self.history[self.history.len() - self.recall].clone()
        };
        self.caret = self.text.len();
    }

    /// A `/q ` prefix is an EXPLICIT queue: the human is saying "behind whatever is
    /// running", so the hint does not need to warn them.
    pub fn explicit_queue(&self) -> bool {
        self.text.starts_with("/q ")
    }

    /// The line is a verb call: `/`, the verb and its arguments. The line itself says it, so
    /// nothing outlives it.
    pub fn is_verb(&self) -> bool {
        self.text.starts_with('/') && !self.explicit_queue()
    }

    /// The text actually sent, with an explicit queue prefix removed.
    pub fn payload_text(text: &str) -> &str {
        text.strip_prefix("/q ").unwrap_or(text).trim()
    }

    /// A verb line parsed into a payload. `read path=a.md limit=200` becomes
    /// `{"type":"read","path":"a.md","limit":200}`.
    ///
    /// Values are typed: a number is a number, `true`/`false` are booleans,
    /// `[a,b,c]` is a LIST, `null` is null, and anything else is a string (quotes
    /// stripped). The list form is not a nicety — `exec.start` takes
    /// `args:list[str]`, and without it `args=hello` went out as a string and was
    /// refused, which looked like the shell doing nothing at all.
    ///
    /// A line with no verb is refused rather than sent as an empty call.
    pub fn parse_verb(line: &str) -> Result<serde_json::Value, String> {
        let line = line.strip_prefix('/').unwrap_or(line).trim();
        let mut it = line.split_whitespace();
        let verb = it
            .next()
            .ok_or_else(|| crate::text("composer.no_verb", &[]))?;
        let mut m = serde_json::Map::new();
        m.insert("type".into(), serde_json::Value::String(verb.to_string()));
        for tok in it {
            let Some((k, v)) = tok.split_once('=') else {
                return Err(crate::text(
                    "composer.no_pair",
                    &[("tok", &format!("{tok:?}"))],
                ));
            };
            m.insert(k.to_string(), scalar(v));
        }
        Ok(serde_json::Value::Object(m))
    }

    /// One value, typed. Shared by the arg parser so a list's elements are read
    /// the same way a bare value is.
    fn one(v: &str) -> serde_json::Value {
        let v = v.trim();
        if v == "null" {
            return serde_json::Value::Null;
        }
        if v == "true" || v == "false" {
            return serde_json::Value::from(v == "true");
        }
        if let Ok(n) = v.parse::<i64>() {
            return serde_json::Value::from(n);
        }
        if let Ok(f) = v.parse::<f64>() {
            return serde_json::Value::from(f);
        }
        serde_json::Value::String(v.trim_matches('"').to_string())
    }

    /// The caret's column, in terminal cells.
    pub fn caret_col(&self) -> u16 {
        self.text[..self.caret].width() as u16
    }
}

/// A value as typed on a verb line. `[a,b]` is a list; `[]` is an empty list.
fn scalar(v: &str) -> serde_json::Value {
    let v = v.trim();
    if let Some(inner) = v.strip_prefix('[').and_then(|x| x.strip_suffix(']')) {
        let inner = inner.trim();
        if inner.is_empty() {
            return serde_json::Value::Array(Vec::new());
        }
        return serde_json::Value::Array(inner.split(',').map(Composer::one).collect());
    }
    Composer::one(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn editing_keeps_the_caret_on_char_boundaries() {
        let mut c = Composer::default();
        for ch in "héllo".chars() {
            c.insert(ch);
        }
        assert_eq!(c.text, "héllo");
        c.left();
        c.left();
        c.left();
        c.left();
        assert_eq!(c.caret, 1, "one byte in, before the two-byte é");
        c.backspace();
        assert_eq!(c.text, "éllo");
        c.delete();
        assert_eq!(c.text, "llo");
    }

    #[test]
    fn kill_word_stops_at_the_previous_space() {
        let mut c = Composer::default();
        c.insert_str("use auth-v2.ts now");
        c.end();
        c.kill_word();
        assert_eq!(c.text, "use auth-v2.ts ");
        c.kill_word();
        assert_eq!(c.text, "use ");
        c.kill_word();
        assert_eq!(c.text, "");
    }

    #[test]
    fn a_palette_opens_only_at_a_word_start() {
        let mut c = Composer::default();
        c.insert('@');
        assert!(matches!(c.palette, Palette::Agents { .. }));

        let mut c = Composer::default();
        c.insert_str("mail");
        c.end();
        c.insert('@');
        assert_eq!(
            c.palette,
            Palette::None,
            "an address is not a palette trigger"
        );
    }

    #[test]
    fn a_paste_never_springs_a_palette() {
        let mut c = Composer::default();
        c.insert_str("@ai /read");
        assert_eq!(c.palette, Palette::None);
        assert_eq!(c.text, "@ai /read");
    }

    #[test]
    fn history_skips_blanks_and_duplicates_and_walks_both_ways() {
        let mut c = Composer::default();
        c.insert_str("   ");
        assert!(c.take().is_none());
        assert!(c.history.is_empty());

        c.insert_str("first");
        c.take();
        c.insert_str("first");
        c.take();
        assert_eq!(c.history, vec!["first"], "a repeat is not new history");

        c.insert_str("second");
        c.take();
        c.recall_back();
        assert_eq!(c.text, "second");
        c.recall_back();
        assert_eq!(c.text, "first");
        c.recall_back();
        assert_eq!(c.text, "first", "there is nothing older");
        c.recall_forward();
        assert_eq!(c.text, "second");
        c.recall_forward();
        assert_eq!(c.text, "", "forward past the newest is the live line");
    }

    #[test]
    fn an_explicit_queue_prefix_is_stripped_from_what_is_sent() {
        let mut c = Composer::default();
        c.insert_str("/q run the tests");
        assert!(c.explicit_queue());
        assert_eq!(Composer::payload_text(&c.text), "run the tests");
        assert_eq!(Composer::payload_text("plain"), "plain");
    }

    #[test]
    fn a_verb_line_becomes_a_typed_payload() {
        let v = Composer::parse_verb("/read path=a.md limit=200 tail=true").unwrap();
        assert_eq!(
            v,
            json!({"type":"read","path":"a.md","limit":200,"tail":true})
        );
        assert_eq!(Composer::parse_verb("ps").unwrap(), json!({"type":"ps"}));
    }

    #[test]
    fn a_malformed_verb_line_is_refused_rather_than_sent() {
        assert!(Composer::parse_verb("").is_err());
        let e = Composer::parse_verb("read pathA").unwrap_err();
        assert!(e.contains("key=value"), "{e}");
    }

    #[test]
    fn a_value_can_be_a_list_because_start_needs_one() {
        // `exec.start` takes args:list[str]. Without this the string form was
        // refused and the pane showed nothing.
        let v = Composer::parse_verb("/start command=echo args=[hello,world]").unwrap();
        assert_eq!(
            v,
            json!({"type":"start","command":"echo","args":["hello","world"]})
        );
        assert_eq!(
            Composer::parse_verb("/start args=[]").unwrap()["args"],
            json!([])
        );
        assert_eq!(
            Composer::parse_verb("/x a=[1,2]").unwrap()["a"],
            json!([1, 2])
        );
    }

    #[test]
    fn null_and_booleans_are_typed_not_stringified() {
        let v = Composer::parse_verb("/x a=null b=true c=false d=1.5").unwrap();
        assert!(v["a"].is_null());
        assert_eq!(v["b"], json!(true));
        assert_eq!(v["c"], json!(false));
        assert_eq!(v["d"], json!(1.5));
    }

    #[test]
    fn a_quoted_value_keeps_its_spacelessness_without_the_quotes() {
        let v = Composer::parse_verb(r#"send text="hello""#).unwrap();
        assert_eq!(v["text"], "hello");
    }

    #[test]
    fn the_caret_column_counts_cells_not_bytes() {
        let mut c = Composer::default();
        c.insert_str("héllo");
        c.end();
        assert_eq!(c.caret_col(), 5, "é is one cell but two bytes");
    }

    #[test]
    fn backspace_keeps_the_palette_until_its_trigger_is_gone() {
        for (trigger, verb) in [
            (
                '@',
                Palette::Agents {
                    query: String::new(),
                    sel: 0,
                },
            ),
            (
                '/',
                Palette::Verbs {
                    query: String::new(),
                    sel: 0,
                },
            ),
        ] {
            let mut c = Composer::default();
            c.insert(trigger);
            c.insert('a');
            assert!(matches!(
                c.palette,
                Palette::Agents { .. } | Palette::Verbs { .. }
            ));
            c.backspace();
            assert_eq!(
                c.palette, verb,
                "one backspace removes the query, the trigger is still there"
            );
            assert_eq!(c.text, trigger.to_string());
            c.backspace();
            assert_eq!(
                c.palette,
                Palette::None,
                "the trigger is gone, so the palette closes"
            );
            assert_eq!(c.text, "");
        }
    }

    /// The caret walks whole characters and stops at both ends; what is typed goes in at it.
    #[test]
    fn the_caret_moves_by_characters_and_stops_at_the_ends() {
        let mut c = Composer::default();
        c.insert_str("né");
        c.right();
        assert_eq!(c.caret, 3, "nothing after the last character");
        c.home();
        assert_eq!(c.caret, 0);
        c.left();
        assert_eq!(c.caret, 0, "nor before the first");
        c.right();
        c.insert('-');
        assert_eq!(c.text, "n-é");
        c.right();
        assert_eq!(c.caret, 4, "over the two bytes of é");
        c.home();
        c.insert('>');
        assert_eq!((c.text.as_str(), c.caret), (">n-é", 1));
    }

    #[test]
    fn a_killed_line_is_gone_and_is_not_history() {
        let mut c = Composer::default();
        c.insert_str("half a thought");
        c.left();
        c.kill_line();
        assert_eq!((c.text.as_str(), c.caret), ("", 0));
        assert!(c.history.is_empty());
        c.insert_str("next");
        assert_eq!(c.take().as_deref(), Some("next"));
    }

    /// The palette's cursor goes round the options it is given, and a list that just emptied
    /// (or no palette at all) moves nothing.
    #[test]
    fn the_palette_cursor_goes_round_its_options() {
        for trigger in ['@', '/'] {
            let mut c = Composer::default();
            c.insert(trigger);
            let sel = |c: &Composer| match &c.palette {
                Palette::Agents { sel, .. } | Palette::Verbs { sel, .. } => *sel,
                Palette::None => panic!("the palette closed"),
            };
            for (d, at) in [(-1, 2), (-1, 1), (1, 2), (1, 0), (1, 1)] {
                c.palette_move(d, 3);
                assert_eq!(sel(&c), at, "{trigger} {d}");
            }
            c.palette_move(1, 0);
            assert_eq!(sel(&c), 1, "no options: it stays");
            c.insert('a');
            assert_eq!(sel(&c), 0, "a narrowed list starts from its top");
        }
        let mut c = Composer::default();
        c.palette_move(1, 3);
        assert_eq!(c.palette, Palette::None);
    }

    /// A locked composer keeps its lock through a switch of agents: it gives no draft and
    /// takes none.
    #[test]
    fn a_locked_composer_gives_no_draft_and_takes_none() {
        let mut other = Composer::default();
        other.insert_str("a held line");
        let held = other.stash().expect("a draft");
        assert_eq!(other.text, "");
        let mut c = Composer {
            mode: Mode::Locked,
            ..Composer::default()
        };
        assert_eq!(c.stash(), None);
        c.restore(held);
        assert_eq!((c.mode, c.text.as_str()), (Mode::Locked, ""));
    }
}
