//! Our own form `xml`: a call is an element, every value in it an element of its own. A
//! value is an object (named values), a list (items) or a text, by what it opens with. No
//! type is written: a value that is no object and no list is given as its text, and the
//! called agent's parser reads it. The replies are the same elements.
//!
//! A text stands as it is. Only a tag of the form inside a text is marked: the first char of
//! the tag is written as an entity, and read back when the rest of the tag follows it.

use super::parts::{Blocks, What};
use super::{Call, Dialect, Reader, XML_ID};
use crate::grammar::Grammar;
use crate::model_format::{fill, texts};
use serde_json::{Map, Value};

/// How deep values nest at most, as the JSON reader takes them.
const DEPTH: usize = 120;
/// How much of a text a fault shows.
const SHOWN: usize = 40;

// ─── texts and names ─────────────────────────────────────────────────────────────────────

/// A char as an entity.
fn entity(c: char) -> String {
    match c {
        '<' => "&lt;".to_string(),
        c => format!("&#{};", u32::from(c)),
    }
}

/// The levels of `&amp;` an entity at the start of `text` is written under, its char and what
/// follows it, when the rest of a reserved tag does.
fn marked<'g>(g: &'g Grammar, text: &str) -> Option<(usize, &'g str)> {
    let mut rest = text.strip_prefix('&')?;
    let mut levels = 0usize;
    while let Some(r) = rest.strip_prefix("amp;") {
        rest = r;
        levels += 1;
    }
    g.reserved().into_iter().find_map(|tag| {
        let mut cs = tag.chars();
        let first = entity(cs.next()?);
        rest.strip_prefix(&first[1..])?
            .starts_with(cs.as_str())
            .then_some((levels, tag))
    })
}

/// `text` as a value holds it: every tag of the form in it marked.
fn mark(g: &Grammar, text: &str) -> String {
    let tags = g.reserved();
    let mut out = String::with_capacity(text.len());
    if text.starts_with('\n') || text.starts_with("\r\n") {
        out.push('\n');
    }
    let mut at = 0usize;
    for (i, c) in text.char_indices() {
        if i < at {
            continue;
        }
        if let Some(tag) = tags.iter().find(|t| text[i..].starts_with(**t)) {
            out.push_str(&text[at..i]);
            out.push_str(&entity(c));
            at = i + c.len_utf8();
            // the rest of the tag holds no tag
            out.push_str(&text[at..i + tag.len()]);
            at = i + tag.len();
        } else if c == '&' && marked(g, &text[i..]).is_some() {
            out.push_str(&text[at..i]);
            out.push_str("&amp;");
            at = i + 1;
        }
    }
    out.push_str(&text[at..]);
    out
}

/// The text a value was written as: the inverse of [`mark`]. A new line after the opening
/// tag is not the text's, nor the one that ends a single line framed so.
fn unmark(g: &Grammar, raw: &str) -> String {
    let framed = raw.strip_prefix("\r\n").or_else(|| raw.strip_prefix('\n'));
    let text = match framed {
        None => raw,
        Some(rest) => rest
            .strip_suffix("\r\n")
            .or_else(|| rest.strip_suffix('\n'))
            .filter(|line| !line.is_empty() && !line.contains('\n'))
            .unwrap_or(rest),
    };
    let mut out = String::with_capacity(text.len());
    let mut at = 0usize;
    while let Some(i) = text[at..].find('&').map(|o| at + o) {
        out.push_str(&text[at..i]);
        match marked(g, &text[i..]) {
            Some((0, tag)) => {
                let first = tag.chars().next().expect("a tag is not empty");
                out.push(first);
                at = i + entity(first).len();
            }
            Some(_) => {
                out.push('&');
                at = i + "&amp;".len();
            }
            None => {
                out.push('&');
                at = i + 1;
            }
        }
    }
    out.push_str(&text[at..]);
    out
}

/// The chars a name is written with entities for.
const IN_NAMES: [(char, &str); 5] = [
    ('&', "&amp;"),
    ('"', "&quot;"),
    ('<', "&lt;"),
    ('>', "&gt;"),
    ('\n', "&#10;"),
];

fn name_out(name: &str) -> String {
    name.chars().fold(String::new(), |mut out, c| {
        match IN_NAMES.iter().find(|(k, _)| *k == c) {
            Some((_, e)) => out.push_str(e),
            None => out.push(c),
        }
        out
    })
}

fn name_in(raw: &str) -> String {
    // `&amp;` last: what it stands before is no entity
    IN_NAMES
        .iter()
        .rev()
        .fold(raw.to_string(), |s, (c, e)| s.replace(e, &c.to_string()))
}

// ─── writing ─────────────────────────────────────────────────────────────────────────────

/// `v` between the tags `open` and `close`; null is the element `empty`.
fn element(g: &Grammar, out: &mut String, open: &str, close: &str, empty: &str, v: &Value) {
    let holds = match v {
        Value::Null => {
            out.push_str(empty);
            return;
        }
        Value::Object(m) => !m.is_empty(),
        Value::Array(a) => !a.is_empty(),
        _ => false,
    };
    out.push_str(open);
    if holds {
        out.push('\n');
        members(g, out, v);
        out.push('\n');
    } else {
        out.push_str(&scalar(g, v));
    }
    out.push_str(close);
}

/// A value with no members: its text.
fn scalar(g: &Grammar, v: &Value) -> String {
    match v {
        Value::String(s) => mark(g, s),
        Value::Object(_) | Value::Array(_) | Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// The members of an object or a list, one element to a line.
fn members(g: &Grammar, out: &mut String, v: &Value) {
    match v {
        Value::Object(m) => {
            for (i, (k, v)) in m.iter().enumerate() {
                if i > 0 {
                    out.push('\n');
                }
                let head = format!("{}{}", g.argument_open(), name_out(k));
                let (open, empty) = (
                    format!("{head}{}", g.name_close()),
                    format!("{head}{}", g.name_empty()),
                );
                element(g, out, &open, g.argument_close(), &empty, v);
            }
        }
        Value::Array(a) => {
            for (i, v) in a.iter().enumerate() {
                if i > 0 {
                    out.push('\n');
                }
                element(g, out, g.item_open(), g.item_close(), g.item_empty(), v);
            }
        }
        _ => {}
    }
}

/// One call as an element.
fn one(g: &Grammar, c: &Call) -> Result<String, String> {
    if !c.arguments.is_object() {
        return Err(crate::REFUSALS
            .text("dialect.xml_args_not_object")
            .to_string());
    }
    let mut out = format!("{}{}{}\n", g.call_open(), name_out(&c.name), g.name_close());
    if c.arguments.as_object().is_some_and(|m| !m.is_empty()) {
        members(g, &mut out, &c.arguments);
        out.push('\n');
    }
    out.push_str(g.call_close());
    Ok(out)
}

/// A reply as elements: an object its named values, a list its items, one text that text.
fn reply(g: &Grammar, v: &Value) -> String {
    match v {
        Value::Object(_) | Value::Array(_) => {
            let mut out = String::new();
            members(g, &mut out, v);
            out
        }
        other => crate::tool_parse::render_reply(other),
    }
}

// ─── reading ─────────────────────────────────────────────────────────────────────────────

/// Why the reading of a call stopped.
enum Stop {
    /// The text ended inside it.
    End,
    /// Its tags cannot be followed any further.
    Lost,
}

/// One walk over a call's elements.
struct Walk<'t> {
    g: &'t Grammar,
    text: &'t str,
    at: usize,
    faults: Vec<String>,
}

/// What holds the members a walk reads.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Named,
    Items,
}

impl<'t> Walk<'t> {
    fn new(g: &'t Grammar, text: &'t str, at: usize) -> Self {
        Self {
            g,
            text,
            at,
            faults: Vec::new(),
        }
    }

    fn rest(&self) -> &'t str {
        &self.text[self.at..]
    }

    fn eat(&mut self, tag: &str) -> bool {
        let hit = self.rest().starts_with(tag);
        if hit {
            self.at += tag.len();
        }
        hit
    }

    fn space(&mut self) {
        self.at += self.rest().len() - self.rest().trim_start().len();
    }

    /// The first tag of the form at or after the place read.
    fn next_tag(&self) -> usize {
        self.g
            .reserved()
            .into_iter()
            .filter_map(|t| self.rest().find(t))
            .min()
            .map_or(self.text.len(), |o| self.at + o)
    }

    fn fault(&mut self, text: &'static str, values: &[(&str, &str)]) {
        let g = self.g;
        let marked_close = mark(g, g.argument_close());
        let mut all: Vec<(&str, &str)> = values.to_vec();
        all.extend([
            ("argument_open", g.argument_open()),
            ("name_close", g.name_close()),
            ("argument_close", g.argument_close()),
            ("argument_close_marked", marked_close.as_str()),
        ]);
        self.faults.push(fill(text, &all));
    }

    /// The name of the opener just begun, and whether it closes itself.
    fn name(&mut self, tag: &str) -> Result<(String, bool), Stop> {
        let rest = self.rest();
        let ends = [(self.g.name_close(), false), (self.g.name_empty(), true)];
        let first = ends
            .iter()
            .filter_map(|(end, empty)| rest.find(end).map(|o| (o, end.len(), *empty)))
            .min();
        let Some((o, len, empty)) = first else {
            if rest.contains(['<', '>', '\n']) {
                self.opener_fault(tag);
                return Err(Stop::Lost);
            }
            return Err(Stop::End);
        };
        let raw = &rest[..o];
        if (raw.is_empty() && tag == self.g.call_open()) || raw.contains(['"', '<', '>', '\n']) {
            self.opener_fault(tag);
            return Err(Stop::Lost);
        }
        self.at += o + len;
        Ok((name_in(raw), empty))
    }

    /// An opener that cannot be read, shown to its end.
    fn opener_fault(&mut self, tag: &str) {
        let line = self.rest().lines().next().unwrap_or_default();
        let shown: String = line
            .find('>')
            .map_or(line, |e| &line[..=e])
            .chars()
            .take(SHOWN)
            .collect();
        let shown = format!("{tag}{shown}");
        self.fault(texts::FAULT_TAG, &[("tag", &shown)]);
    }

    /// The value of the element `path`, up to its closer `close`, which is taken.
    fn value(&mut self, path: &str, close: &str, depth: usize) -> Result<Value, Stop> {
        let from = self.at;
        self.space();
        let g = self.g;
        if self.rest().starts_with(g.argument_open()) {
            return self.members(path, close, Kind::Named, depth);
        }
        if self.rest().starts_with(g.item_open()) || self.rest().starts_with(g.item_empty()) {
            return self.members(path, close, Kind::Items, depth);
        }
        self.at = from;
        let rest = self.rest();
        let end = rest.find(close);
        // a call or a named value begun, or the call's end, before the closer: it is missing
        let broken = [g.call_open(), g.call_close(), g.argument_open()]
            .into_iter()
            .filter_map(|t| rest[..end.unwrap_or(rest.len())].find(t))
            .min();
        match (broken, end) {
            (Some(o), _) => {
                self.at += o;
                self.fault(texts::FAULT_NOT_CLOSED, &[("path", path), ("close", close)]);
                Err(Stop::Lost)
            }
            (None, Some(e)) => {
                self.at += e + close.len();
                Ok(Value::String(unmark(g, &rest[..e])))
            }
            (None, None) => Err(Stop::End),
        }
    }

    /// The members of `path` up to `close`, which is taken: all named, or all items.
    fn members(
        &mut self,
        path: &str,
        close: &str,
        kind: Kind,
        depth: usize,
    ) -> Result<Value, Stop> {
        let (mut named, mut items) = (Map::new(), Vec::new());
        self.each(path, close, kind, depth, &mut named, &mut items)?;
        Ok(match kind {
            Kind::Named => Value::Object(named),
            Kind::Items => Value::Array(items),
        })
    }

    fn each(
        &mut self,
        path: &str,
        close: &str,
        kind: Kind,
        depth: usize,
        named: &mut Map<String, Value>,
        items: &mut Vec<Value>,
    ) -> Result<(), Stop> {
        let g = self.g;
        if depth > DEPTH {
            self.faults.push(super::unread());
            return Err(Stop::Lost);
        }
        let mut mixed = false;
        loop {
            self.space();
            if self.eat(close) {
                return Ok(());
            }
            let rest = self.rest();
            let got = if rest.starts_with(g.argument_open()) {
                self.at += g.argument_open().len();
                let (key, empty) = self.name(g.argument_open())?;
                let at = if path.is_empty() {
                    key.clone()
                } else {
                    format!("{path}.{key}")
                };
                let v = if empty {
                    Value::Null
                } else {
                    self.value(&at, g.argument_close(), depth + 1)?
                };
                if kind == Kind::Named && named.insert(key, v).is_some() {
                    self.fault(texts::FAULT_TWICE, &[("path", &at)]);
                }
                Kind::Named
            } else if self.eat(g.item_empty()) {
                items.push(Value::Null);
                Kind::Items
            } else if self.eat(g.item_open()) {
                let at = format!("{path}[{}]", items.len());
                let v = self.value(&at, g.item_close(), depth + 1)?;
                items.push(v);
                Kind::Items
            } else {
                return Err(self.lost(path, close));
            };
            if got != kind && !mixed {
                mixed = true;
                let holder = if path.is_empty() { "arguments" } else { path };
                self.fault(texts::FAULT_MIXED_VALUES, &[("path", holder)]);
            }
        }
    }

    /// What stands where a member or the closer `close` of `path` belongs.
    fn lost(&mut self, path: &str, close: &str) -> Stop {
        let g = self.g;
        let rest = self.rest();
        if rest.is_empty() {
            return Stop::End;
        }
        let holder = if path.is_empty() { "arguments" } else { path };
        // a tag still coming
        if g.reserved().into_iter().any(|t| t.starts_with(rest)) {
            return Stop::End;
        }
        if rest.starts_with(g.call_close()) || rest.starts_with(g.call_open()) {
            self.fault(
                texts::FAULT_NOT_CLOSED,
                &[("path", holder), ("close", close)],
            );
            return Stop::Lost;
        }
        if let Some(tag) = [g.argument_close(), g.item_close()]
            .into_iter()
            .find(|t| rest.starts_with(*t))
        {
            self.fault(texts::FAULT_STRAY_CLOSER, &[("tag", tag)]);
            return Stop::Lost;
        }
        let stem = g.argument_open().split(' ').next().unwrap_or_default();
        if rest.starts_with(stem) {
            self.opener_fault("");
            return Stop::Lost;
        }
        let text = rest[..self.next_tag() - self.at].trim();
        let text: String = text.chars().take(SHOWN).collect();
        self.fault(texts::FAULT_TEXT_BETWEEN, &[("path", holder), ("text", &text)]);
        Stop::Lost
    }
}

/// The named values `text` starts with and no call opener stands before, the closer of a
/// call after them taken too: what they hold and where they end.
pub(super) fn bare(g: &Grammar, text: &str) -> (Map<String, Value>, usize) {
    let mut args = Map::new();
    let mut w = Walk::new(g, text, 0);
    let mut end = 0usize;
    loop {
        w.space();
        if !w.eat(g.argument_open()) {
            break;
        }
        let Ok((key, empty)) = w.name(g.argument_open()) else {
            break;
        };
        let v = if empty {
            Value::Null
        } else {
            match w.value(&key, g.argument_close(), 1) {
                Ok(v) => v,
                Err(_) => break,
            }
        };
        args.insert(key, v);
        end = w.at;
    }
    if let Some(after) = text[end..].trim_start().strip_prefix(g.call_close()) {
        end = text.len() - after.len();
    }
    (args, end)
}

/// `routing` and `payload` of `call` when one is written as JSON text: the fault that says
/// so, and the call with what the text holds.
fn json_inside(g: &Grammar, call: &Call) -> Option<(String, Vec<Call>)> {
    let args = call.arguments.as_object()?;
    let mut fixed = args.clone();
    let mut why = Vec::new();
    let mut whole = true;
    for key in [g.key("routing"), g.key("payload")] {
        let Some(Value::String(s)) = args.get(key) else {
            continue;
        };
        if !s.trim_start().starts_with(['{', '[']) {
            continue;
        }
        why.push(fill(
            texts::FAULT_JSON_VALUE,
            &[
                ("path", key),
                ("argument_open", g.argument_open()),
                ("name_close", g.name_close()),
            ],
        ));
        match serde_json::from_str::<Value>(s) {
            Ok(v @ Value::Object(_)) => {
                fixed.insert(key.to_string(), v);
            }
            _ => whole = false,
        }
    }
    let calls = whole.then(|| Call {
        name: call.name.clone(),
        arguments: Value::Object(fixed),
    });
    (!why.is_empty()).then(|| (why.join("; "), calls.into_iter().collect()))
}

/// Where a call that cannot be followed past `from` ends: at its own closer. A call quoted
/// in a value of it closes itself first, so it is never read as one that stands alone.
fn own_end(g: &Grammar, text: &str, from: usize) -> Option<usize> {
    let (mut at, mut open) = (from, 1usize);
    loop {
        let shut = at + text[at..].find(g.call_close())?;
        open += text[at..shut].matches(g.call_open()).count();
        open -= 1;
        at = shut + g.call_close().len();
        if open == 0 {
            return Some(at);
        }
    }
}

/// The call block `text` opens with: where it ends, and what it holds.
pub(super) fn block(g: &Grammar, text: &str) -> (usize, What) {
    let mut w = Walk::new(g, text, g.call_open().len());
    let (mut named, mut items) = (Map::new(), Vec::new());
    let mut tool = String::new();
    let read = match w.name(g.call_open()) {
        Ok((name, true)) => {
            tool = name;
            Ok(())
        }
        Ok((name, false)) => {
            tool = name;
            w.each("", g.call_close(), Kind::Named, 0, &mut named, &mut items)
        }
        Err(stop) => Err(stop),
    };
    let call = Call {
        name: tool,
        arguments: Value::Object(named),
    };
    let faults = w.faults.join("; ");
    let begun = || {
        if call.name.is_empty() {
            Vec::new()
        } else {
            vec![call.clone()]
        }
    };
    match read {
        Ok(()) if faults.is_empty() => {
            let what = match json_inside(g, &call) {
                Some((why, calls)) => What::Fault(why, calls),
                None => What::Calls(vec![call]),
            };
            (w.at, what)
        }
        Ok(()) => (w.at, What::Fault(faults, Vec::new())),
        Err(Stop::End) => {
            let cut = texts::FAULT_CUT.to_string();
            let why = if faults.is_empty() { cut } else { faults };
            (text.len(), What::Open(why, begun()))
        }
        Err(Stop::Lost) => {
            match own_end(g, text, w.at) {
                Some(end) => (end, What::Fault(faults, Vec::new())),
                None => (text.len(), What::Open(faults, begun())),
            }
        }
    }
}

/// Our own form `xml`, written in the grammar `g`.
pub fn xml_dialect(g: &'static Grammar) -> Dialect {
    Dialect {
        id: XML_ID,
        grammar: g,
        form: super::FORM_BLOCK,
        rows_are_its_text: false,
        reader: Reader::Blocks(Blocks {
            openers: vec![g.call_open()],
            ahead: String::new(),
            block: Box::new(move |text| vec![block(g, text)]),
        }),
        calls: Box::new(move |calls| {
            calls
                .iter()
                .map(|c| one(g, c))
                .collect::<Result<Vec<_>, _>>()
                .map(|v| v.join("\n"))
        }),
        reply: Box::new(move |v| Ok(reply(g, v))),
    }
}
