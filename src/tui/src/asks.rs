//! THE QUESTIONS THE CHATS ASK THE PERSON (#1260), as this shell shows and answers them. Each
//! question is the asking chat's own (`fantastic_ai::asked`): it lives in that chat's history,
//! and an answer is a message to that chat with the question's `re`. The shell holds a copy of
//! what is open now ([`Asks`]), read again whenever a chat says one opened or closed.
//!
//! - WHERE IT ASKED. The chat's own view draws a question in the place of the row that holds it
//!   ([`Placed`]). Questions with nobody else's message between them are ONE block, one of them
//!   shown at a time; an answered one folds to a line, a withdrawn one leaves.
//! - THE KEYS. Nothing takes the focus: Ctrl-N goes to the next open question ([`App::ask_next`])
//!   and gives the block the keyboard ([`key`]), Esc gives it back. The input line answers none.

use std::collections::HashMap;

use crossterm::event::{KeyCode as K, KeyEvent, KeyModifiers};
use fantastic_ai::asked::{answer_in, asks_in};
use fantastic_ai::grammar::Grammar;
use fantastic_ai::route::header;
use serde_json::{json, Value};

use crate::app::{App, Focus};
use crate::panel::ratatui_panel::RatatuiPanel;
use crate::ui::chrome::clip_str;
use crate::ui::composer::Mode;
use fantastic_host::model::{AgentId, RowId};

/// One open question.
#[derive(Debug, Clone, PartialEq)]
pub struct Ask {
    /// What its answer points back at. Ids grow, so a smaller one waits longer.
    pub re: RowId,
    /// The chat that asks: the answer goes to it.
    pub asker: AgentId,
    /// The answers it offers; the person's own words are always one more.
    pub options: Vec<String>,
}

/// The open questions as the chats hold them, the longest waiting first. A `confirm` offers yes
/// and no, as on the page.
fn read(all: &[Value]) -> Vec<Ask> {
    let mut open: Vec<Ask> = all
        .iter()
        .filter_map(|q| {
            let options = if q["kind"] == "confirm" {
                vec!["yes".to_string(), "no".to_string()]
            } else {
                let given = q["options"].as_array().into_iter().flatten();
                given
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            };
            Some(Ask {
                re: q["re"].as_i64()?,
                asker: q["asker"].as_str()?.into(),
                options,
            })
        })
        .collect();
    open.sort_by_key(|a| a.re);
    open
}

/// The questions this shell knows of, and where the person is in them.
#[derive(Debug, Default)]
pub struct Asks {
    /// What is open, the longest waiting first.
    pub open: Vec<Ask>,
    /// The answers sent from here: such a question is not open here any more, whatever a read
    /// taken before the answer landed still says.
    given: HashMap<RowId, String>,
    /// The question the person is at, and its chat.
    at: Option<(AgentId, RowId)>,
    /// The answer field of the question the person is at takes the keys.
    typing: bool,
    /// What was typed for a question and not sent.
    text: HashMap<RowId, String>,
    /// The chats [`App::ask_next`] went through in this round.
    round: Vec<AgentId>,
}

impl Asks {
    /// How many questions `chat` asks.
    #[must_use]
    pub fn count(&self, chat: &str) -> usize {
        self.open.iter().filter(|a| a.asker == *chat).count()
    }

    fn is_open(&self, re: RowId) -> bool {
        self.open.iter().any(|a| a.re == re)
    }

    /// The question the person is at in `chat` while it is open; else its longest waiting one.
    /// None for the one they are at (`inside` the questions) once it is closed: it is `n` that
    /// goes on, so a key pressed twice answers no second question.
    fn current(&self, chat: &str, inside: bool) -> Option<&Ask> {
        let mut mine = self.open.iter().filter(|a| a.asker == *chat);
        match &self.at {
            Some((c, re)) if c == chat && self.is_open(*re) => mine.find(|a| a.re == *re),
            Some((c, _)) if c == chat && inside => None,
            _ => mine.next(),
        }
    }

    /// What the view of `chat` draws.
    fn of(&self, chat: &str, inside: bool) -> Chat {
        let current = self.current(chat, inside);
        Chat {
            open: self
                .open
                .iter()
                .filter(|a| a.asker == *chat)
                .cloned()
                .collect(),
            given: self.given.clone(),
            current: current.map(|a| a.re),
            live: inside,
            typing: inside && self.typing,
            text: current.and_then(|a| self.text.get(&a.re).cloned()),
        }
    }
}

/// The questions of one chat, as its view draws them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Chat {
    open: Vec<Ask>,
    given: HashMap<RowId, String>,
    current: Option<RowId>,
    /// The questions have the keyboard.
    live: bool,
    typing: bool,
    /// What was typed for the current one.
    text: Option<String>,
}

/// A run of questions in a chat's rows: the item drawn for it, and each question's text.
#[derive(Debug)]
struct Block {
    item: usize,
    asks: Vec<(RowId, String)>,
}

/// A chat's `rows` reply with its questions drawn where they were asked.
#[derive(Debug)]
pub struct Placed {
    /// The reply as the chat gave it.
    pub raw: Value,
    blocks: Vec<Block>,
    /// The text of each answer the rows hold.
    answers: HashMap<RowId, String>,
}

impl Placed {
    /// The questions of `raw`, the `rows` reply of chat `own`, and the reply to draw: a run of
    /// questions is one item where the first of them was asked, every other row is as it was.
    /// [`Placed::fill`] writes the items.
    pub fn new(raw: &Value, own: &AgentId) -> (Self, Value) {
        let g = Grammar::shipped();
        let content = |r: &Value| fantastic_ai::folds::row_content(r).to_string();
        let (mut blocks, mut answers) = (Vec::<Block>::new(), HashMap::new());
        let mut items: Vec<Value> = Vec::new();
        // the last block takes the next question too: nobody else wrote since
        let mut run = false;
        for row in raw["rows"].as_array().into_iter().flatten() {
            let asks = asks_in(row, own);
            if asks.is_empty() {
                let by = row["attributes"]["source"].as_str();
                run &= by.is_none_or(|s| s == *own);
                if let Some(re) = answer_in(row, own) {
                    let text = content(row);
                    let from = header::vouched(g, &text).map_or(0, |v| v.end);
                    answers.insert(re, text[from..].trim().to_string());
                }
                items.push(row.clone());
                continue;
            }
            // what else the row answers stays a row
            let mut rest = row.clone();
            let text = content(row);
            let kept: Vec<&str> = header::blocks(g, &text)
                .into_iter()
                .filter(|b| {
                    rest["content"] = json!(b);
                    asks_in(&rest, own).is_empty()
                })
                .collect();
            if !kept.is_empty() {
                rest["content"] = json!(kept.join("\n\n"));
                items.push(rest);
            }
            if !run {
                blocks.push(Block {
                    item: items.len(),
                    asks: Vec::new(),
                });
                items.push(Value::Null);
                run = true;
            }
            if let Some(b) = blocks.last_mut() {
                b.asks
                    .extend(asks.iter().filter_map(|q| {
                        Some((q["re"].as_i64()?, q["text"].as_str()?.to_string()))
                    }));
            }
        }
        let mut shown = raw.clone();
        if raw["rows"].is_array() {
            shown["rows"] = Value::Array(items);
        }
        let placed = Self {
            raw: raw.clone(),
            blocks,
            answers,
        };
        (placed, shown)
    }

    /// Write each block's item in `shown`, as `chat` has its questions now.
    pub fn fill(&self, shown: &mut Value, chat: &Chat) {
        for b in &self.blocks {
            let (mark, text) = self.lines(b, chat);
            shown["rows"][b.item] = json!({"kind": "inquiry", "role": mark, "content": text});
        }
    }

    /// The item question `re` is drawn in.
    #[must_use]
    pub fn item(&self, re: RowId) -> Option<usize> {
        let of = |b: &&Block| b.asks.iter().any(|(r, _)| *r == re);
        self.blocks.iter().find(of).map(|b| b.item)
    }

    /// A block as a row of the chat: the mark in the place of its role, and its lines. The
    /// answered ones first, a line each, then ONE open question with its answers.
    fn lines(&self, b: &Block, chat: &Chat) -> (&'static str, String) {
        let mut out: Vec<(&'static str, String)> = Vec::new();
        let mut open: Vec<(&Ask, &str)> = Vec::new();
        for (re, text) in &b.asks {
            if let Some(a) = chat.open.iter().find(|a| a.re == *re) {
                open.push((a, text));
            } else if let Some(answer) = self.answers.get(re).or_else(|| chat.given.get(re)) {
                let (q, a) = (
                    clip_str(&one_line(text), 40),
                    clip_str(&one_line(answer), 24),
                );
                out.push(("✓", format!("{q} → {a}")));
            }
        }
        let here = open.iter().position(|(a, _)| Some(a.re) == chat.current);
        if let Some((ask, text)) = open.get(here.unwrap_or(0)) {
            let live = chat.live && here.is_some();
            let mut said = String::new();
            if open.len() > 1 {
                let (i, n) = ((here.unwrap_or(0) + 1).to_string(), open.len().to_string());
                said = crate::text("asks.place", &[("i", &i), ("n", &n)]) + " · ";
            }
            said += text;
            for (i, o) in ask.options.iter().enumerate() {
                // a digit picks one of the first nine; a later one is typed
                let n = if i < 9 {
                    (i + 1).to_string()
                } else {
                    "·".into()
                };
                said += &format!("\n   {n} {o}");
            }
            let typed = chat.text.as_deref().filter(|_| here.is_some());
            said += "\n   › ";
            said += &match (live && chat.typing, typed) {
                (true, t) => format!("{}▏", t.unwrap_or_default()),
                (false, Some(t)) => t.to_string(),
                (false, None) => crate::text("asks.field", &[]),
            };
            out.push((if live { "▸" } else { "?" }, said));
        }
        let mark = out.first().map_or("", |(m, _)| *m);
        let mut text = String::new();
        for (i, (m, l)) in out.iter().enumerate() {
            if i > 0 {
                text += &format!("\n{m}  ");
            }
            text += l;
        }
        (mark, text)
    }
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A key while the questions have the keyboard.
pub fn key(app: &mut App, k: KeyEvent) {
    let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
    if app.asks_typing() {
        let Some((_, re)) = app.asks.at.clone() else {
            return;
        };
        let text = app.asks.text.entry(re).or_default();
        match k.code {
            K::Enter => {
                let line = text.trim().to_string();
                if !app.asks.is_open(re) {
                    app.ask_leave_field();
                } else if !line.is_empty() {
                    app.answer(&line);
                }
            }
            K::Esc => app.ask_leave_field(),
            K::Backspace => {
                text.pop();
            }
            K::Char('u') if ctrl => text.clear(),
            K::Char(c) if !ctrl => text.push(c),
            _ => {}
        }
        app.dirty = true;
        return;
    }
    let current = app.selected().and_then(|c| app.asks.current(c, true));
    match k.code {
        K::Esc => app.focus = Focus::Composer,
        K::Char('n') if !ctrl => app.ask_next(),
        K::Enter => app.asks.typing = current.is_some(),
        K::Char(c @ '1'..='9') => {
            let i = c as usize - '1' as usize;
            if let Some(o) = current.and_then(|a| a.options.get(i).cloned()) {
                app.answer(&o);
            }
        }
        _ => {}
    }
    app.dirty = true;
}

impl App {
    /// The answer field has the keyboard: every letter is text.
    #[must_use]
    pub fn asks_typing(&self) -> bool {
        self.focus == Focus::Asks && self.asks.typing
    }

    /// Pasted text goes into the answer field, on its one line.
    pub fn ask_paste(&mut self, s: &str) {
        if let Some((_, re)) = &self.asks.at {
            let text = self.asks.text.entry(*re).or_default();
            text.extend(s.chars().filter(|c| !c.is_control()));
        }
    }

    /// THE NEXT OPEN QUESTION. From the input: the one the selected chat shows. From a question:
    /// the one after it in its chat. A chat with none left gives way to the next chat, the one
    /// whose question waits longest first, each once a round; its chat is opened at the question.
    pub fn ask_next(&mut self) {
        let inside = self.focus == Focus::Asks;
        self.ask_leave_field();
        let here = self.selected().cloned().unwrap_or_default();
        let next = if inside {
            let at = self.asks.at.as_ref().map_or(RowId::MIN, |(_, re)| *re);
            let mut later = self.asks.open.iter();
            later.find(|a| a.asker == here && a.re > at)
        } else {
            self.asks.current(&here, false)
        };
        if let Some(a) = next.cloned() {
            self.ask_go(&a);
            return;
        }
        if !self.asks.round.contains(&here) {
            self.asks.round.push(here.clone());
        }
        // two rounds see every chat, those this one went through before too
        for fresh in [false, true] {
            if fresh {
                self.asks.round = vec![here.clone()];
            }
            loop {
                let round = &self.asks.round;
                let waits = |a: &&Ask| !round.contains(&a.asker);
                let Some(a) = self.asks.open.iter().find(waits).cloned() else {
                    break;
                };
                self.asks.round.push(a.asker.clone());
                if self.ask_go(&a) {
                    self.asks.round.pop();
                    return;
                }
            }
        }
        // no other chat asks: this one's from the start (the ones gone past)
        let first = self.asks.open.iter().find(|a| a.asker == here).cloned();
        match first {
            Some(a) => {
                self.ask_go(&a);
            }
            None => self.note(crate::text("asks.none", &[])),
        }
    }

    /// Be at question `a`: its chat is open, scrolled to it, and it has the keyboard. False when
    /// its chat is not in the tree.
    fn ask_go(&mut self, a: &Ask) -> bool {
        if self.selected() != Some(&a.asker) || !self.panels.contains_key(&a.asker) {
            if !self.reveal(&a.asker) {
                return false;
            }
        }
        self.asks.at = Some((a.asker.clone(), a.re));
        self.focus = Focus::Asks;
        self.show_asks();
        if let Some(p) = self.asks_panel() {
            p.go_to(a.re);
        }
        self.dirty = true;
        true
    }

    /// Leave the answer field; what was typed waits for its question, or, when that was closed
    /// meanwhile, goes to the input's history: it is sent to nobody.
    fn ask_leave_field(&mut self) {
        let was = std::mem::take(&mut self.asks.typing);
        let Some((_, re)) = self.asks.at.clone().filter(|_| was) else {
            return;
        };
        if self.asks.text.get(&re).is_some_and(|t| t.trim().is_empty()) {
            self.asks.text.remove(&re);
        }
        self.ask_drop_closed();
    }

    /// The person's answer to the question they are at: a message to its chat with its `re`.
    fn answer(&mut self, text: &str) {
        if self.composer.mode == Mode::Locked {
            self.note(crate::keys::composer_hint(self));
            return;
        }
        let Some((chat, re)) = self.asks.at.clone() else {
            return;
        };
        self.say(&chat, text, Some(re));
        self.asks.typing = false;
        self.asks.text.remove(&re);
        self.asks.given.insert(re, text.to_string());
        self.asks.open.retain(|a| a.re != re);
        self.ask_drop_closed();
        self.reflow();
    }

    /// The questions open now, as the chats hold them. No focus, no scroll and no typed text
    /// moves with them.
    pub fn asks_read(&mut self, open: &[Value]) {
        self.asks.open = read(open);
        let given = &self.asks.given;
        self.asks.open.retain(|a| !given.contains_key(&a.re));
        self.ask_drop_closed();
        self.reflow();
    }

    /// An act was refused: an answer sent may not have been taken, so what is open is read again.
    pub fn asks_refused(&mut self) {
        if !self.asks.given.is_empty() {
            self.asks.given.clear();
            self.asks_due = true;
        }
    }

    /// What was typed for a question closed since goes to the input's history (not while its
    /// field is still open: the keys pressed next are meant for it). With nothing open left the
    /// keyboard goes back to the input.
    fn ask_drop_closed(&mut self) {
        let at = self.asks.at.as_ref().map(|(_, re)| *re);
        let held = at.filter(|_| self.asks.typing);
        let mut closed: Vec<RowId> = self.asks.text.keys().copied().collect();
        closed.retain(|re| !self.asks.is_open(*re) && Some(*re) != held);
        for re in closed {
            let line = self.asks.text.remove(&re).unwrap_or_default();
            if !line.trim().is_empty() {
                self.composer.keep_in_history(line.trim());
                self.note(crate::text("asks.kept", &[]));
            }
        }
        if self.focus == Focus::Asks && self.asks.open.is_empty() && held.is_none() {
            self.focus = Focus::Composer;
        }
    }

    fn asks_panel(&mut self) -> Option<&mut RatatuiPanel> {
        let chat = self.selected().cloned()?;
        let p = self.panels.get_mut(&chat)?;
        p.as_any_mut().downcast_mut::<RatatuiPanel>()
    }

    /// The selected chat's view draws its questions as they are now (the ViewModel's step).
    pub fn show_asks(&mut self) {
        let inside = self.focus == Focus::Asks;
        let Some(chat) = self.selected().map(|c| self.asks.of(c, inside)) else {
            return;
        };
        if let Some(p) = self.asks_panel() {
            p.set_asks(chat);
        }
    }

    /// The line above the input: where the person is in the selected chat's questions, and the
    /// keys. None while it asks nothing.
    #[must_use]
    pub fn asks_line(&self) -> Option<String> {
        let chat = self.selected()?;
        let inside = self.focus == Focus::Asks;
        let n = self.asks.count(chat);
        let current = self.asks.current(chat, inside);
        if n == 0 && !inside {
            return None;
        }
        let Some(a) = current else {
            if self.asks.typing {
                return Some(crate::text("asks.closed", &[]));
            }
            let (n, all) = (n.to_string(), self.asks.open.len().to_string());
            return Some(crate::text("asks.left", &[("n", &n), ("all", &all)]));
        };
        let mine = self.asks.open.iter().filter(|o| o.asker == *chat);
        let i = (mine.take_while(|o| o.re != a.re).count() + 1).to_string();
        let at = crate::text("asks.here", &[("i", &i), ("n", &n.to_string())]);
        let keys = match (inside, self.asks.typing, a.options.is_empty()) {
            (false, ..) => crate::text("asks.enter", &[]),
            (_, true, _) => crate::text("asks.typing", &[]),
            (_, _, false) => crate::text("asks.pick", &[]),
            (_, _, true) => crate::text("asks.type", &[]),
        };
        Some(format!("{at} · {keys}"))
    }
}

#[cfg(test)]
#[path = "asks_tests.rs"]
mod tests;
