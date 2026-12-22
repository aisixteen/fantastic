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

// ─── the tags ─────────────────────────────────────────────────────────────────────

/// The tags of a form whose values are elements: ours, and a model family's own.
#[derive(Clone)]
pub(super) struct Tags<'g> {
    /// What no text may hold unmarked.
    pub reserved: Vec<&'g str>,
    pub call_open: &'g str,
    pub call_close: &'g str,
    /// What ends a call's name.
    pub call_name_close: &'g str,
    /// The arguments that are objects, never JSON text.
    pub objects: [&'g str; 2],
    /// What opens a named value, before its name.
    pub name_open: &'g str,
    pub name_close: &'g str,
    pub name_empty: &'g str,
    /// What closes a named value; the name stands before the last char where `named_close`.
    pub close: &'g str,
    pub named_close: bool,
    pub item_open: &'g str,
    pub item_close: &'g str,
    pub item_empty: &'g str,
    /// The name a list's items carry where they open as a named value does (else empty).
    pub item_name: &'g str,
    /// The word a null is written as (empty: an element with no content).
    pub null: &'g str,
    /// One element to a line, and the new line a text may be framed with is not the text's.
    pub lines: bool,
}

impl<'g> Tags<'g> {
    /// Our own form's, in the grammar `g`.
    pub(super) fn of(g: &'g Grammar) -> Self {
        Self {
            reserved: g.reserved().to_vec(),
            call_open: g.call_open(),
            call_close: g.call_close(),
            call_name_close: g.name_close(),
            objects: [g.key("routing"), g.key("payload")],
            name_open: g.argument_open(),
            name_close: g.name_close(),
            name_empty: g.name_empty(),
            close: g.argument_close(),
            named_close: false,
            item_open: g.item_open(),
            item_close: g.item_close(),
            item_empty: g.item_empty(),
            item_name: "",
            null: "",
            lines: true,
        }
    }

    /// What closes the value named `raw`, the name as written.
    fn closer(&self, raw: &str) -> String {
        match self.close.char_indices().next_back() {
            Some((at, _)) if self.named_close => {
                format!("{}{raw}{}", &self.close[..at], &self.close[at..])
            }
            _ => self.close.to_string(),
        }
    }

    /// What every closer of a named value starts with.
    fn close_stem(&self) -> &'g str {
        match self.close.char_indices().next_back() {
            Some((at, _)) if self.named_close => &self.close[..at],
            _ => self.close,
        }
    }

    /// What closes a call, and each value in one.
    pub(super) fn closers(&self) -> Vec<&'g str> {
        vec![self.call_close, self.close_stem(), self.item_close]
    }

    fn at_item(&self, rest: &str) -> bool {
        rest.starts_with(self.item_open) || rest.starts_with(self.item_empty)
    }

    fn at_name(&self, rest: &str) -> bool {
        rest.starts_with(self.name_open)
            && !self.at_item(rest)
            && !rest.starts_with(self.close_stem())
            && !rest.starts_with(self.call_open)
            && !rest.starts_with(self.call_close)
    }
}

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
fn marked<'g>(tags: &[&'g str], text: &str) -> Option<(usize, &'g str)> {
    let mut rest = text.strip_prefix('&')?;
    let mut levels = 0usize;
    while let Some(r) = rest.strip_prefix("amp;") {
        rest = r;
        levels += 1;
    }
    tags.iter().copied().find_map(|tag| {
        let mut cs = tag.chars();
        let first = entity(cs.next()?);
        rest.strip_prefix(&first[1..])?
            .starts_with(cs.as_str())
            .then_some((levels, tag))
    })
}

/// `text` with every one of `tags` in it marked.
pub(super) fn mark(tags: &[&str], text: &str) -> String {
    let mut out = String::with_capacity(text.len());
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
        } else if c == '&' && marked(tags, &text[i..]).is_some() {
            out.push_str(&text[at..i]);
            out.push_str("&amp;");
            at = i + 1;
        }
    }
    out.push_str(&text[at..]);
    out
}

/// The inverse of [`mark`].
pub(super) fn unmark(tags: &[&str], text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0usize;
    while let Some(i) = text[at..].find('&').map(|o| at + o) {
        out.push_str(&text[at..i]);
        match marked(tags, &text[i..]) {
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

/// Whether `text` is the null word of `t`, or that word marked.
fn is_null_word(t: &Tags, text: &str) -> bool {
    !t.null.is_empty()
        && (text == t.null
            || (text.ends_with(&t.null[1..])
                && marked(&[t.null], text).is_some_and(|(levels, tag)| {
                    text.len()
                        == "&".len() + levels * "amp;".len() + entity_of(tag).len() - 1 + tag.len()
                            - 1
                })))
}

/// The first char of `tag` as an entity.
fn entity_of(tag: &str) -> String {
    entity(tag.chars().next().expect("a tag is not empty"))
}

/// `text` as an element holds it.
fn text_out(t: &Tags, text: &str) -> String {
    if is_null_word(t, text) {
        return mark(&[t.null], text);
    }
    let marked = mark(&t.reserved, text);
    if t.lines && (text.starts_with('\n') || text.starts_with("\r\n")) {
        return format!("\n{marked}");
    }
    marked
}

/// The text a value was written as: the inverse of [`text_out`]. Where the form frames its
/// texts, a new line after the opening tag is not the text's, nor the one that ends a single
/// line framed so.
fn text_in(t: &Tags, raw: &str) -> String {
    if is_null_word(t, raw) {
        return unmark(&[t.null], raw);
    }
    let framed = raw
        .strip_prefix("\r\n")
        .or_else(|| raw.strip_prefix('\n'))
        .filter(|_| t.lines);
    let text = match framed {
        None => raw,
        Some(rest) => rest
            .strip_suffix("\r\n")
            .or_else(|| rest.strip_suffix('\n'))
            .filter(|line| !line.is_empty() && !line.contains('\n'))
            .unwrap_or(rest),
    };
    unmark(&t.reserved, text)
}

/// The chars a name is written with entities for.
const IN_NAMES: [(char, &str); 5] = [
    ('&', "&amp;"),
    ('"', "&quot;"),
    ('<', "&lt;"),
    ('>', "&gt;"),
    ('\n', "&#10;"),
];

pub(super) fn name_out(name: &str) -> String {
    name.chars().fold(String::new(), |mut out, c| {
        match IN_NAMES.iter().find(|(k, _)| *k == c) {
            Some((_, e)) => out.push_str(e),
            None => out.push(c),
        }
        out
    })
}

pub(super) fn name_in(raw: &str) -> String {
    // `&amp;` last: what it stands before is no entity
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(i) = rest.find("&#") {
        let digits = &rest[i + 2..];
        let c = digits
            .find(';')
            .and_then(|e| Some((e, char::from_u32(digits[..e].parse().ok()?)?)));
        out.push_str(&rest[..i]);
        match c {
            Some((e, c)) => {
                out.push(c);
                rest = &digits[e + 1..];
            }
            None => {
                out.push_str("&#");
                rest = digits;
            }
        }
    }
    out.push_str(rest);
    IN_NAMES
        .iter()
        .rev()
        .fold(out, |s, (c, e)| s.replace(e, &c.to_string()))
}

// ─── writing ─────────────────────────────────────────────────────────────────────────────

/// `v` between the tags `open` and `close`; null is the element `empty`, or its word.
fn element(t: &Tags, out: &mut String, open: &str, close: &str, empty: &str, v: &Value) {
    if v.is_null() && t.null.is_empty() {
        out.push_str(empty);
        return;
    }
    out.push_str(open);
    out.push_str(&inner(t, v));
    out.push_str(close);
}

/// What stands between the tags of the value `v`.
pub(super) fn inner(t: &Tags, v: &Value) -> String {
    let holds = match v {
        Value::Object(m) => !m.is_empty(),
        Value::Array(a) => !a.is_empty(),
        _ => false,
    };
    let mut out = String::new();
    if holds {
        let line = if t.lines { "\n" } else { "" };
        out.push_str(line);
        members(t, &mut out, v);
        out.push_str(line);
    } else {
        out.push_str(&match v {
            Value::String(s) => text_out(t, s),
            Value::Null => t.null.to_string(),
            Value::Object(_) | Value::Array(_) => String::new(),
            other => other.to_string(),
        });
    }
    out
}

/// The name of a value as its tags hold it.
pub(super) fn key_out(t: &Tags, k: &str) -> String {
    if !t.item_name.is_empty() && k == t.item_name {
        // no item of a list
        let first = k.chars().next().expect("a name is not empty");
        return format!("&#{};{}", u32::from(first), &k[first.len_utf8()..]);
    }
    name_out(k)
}

/// The members of an object or a list, where the form says so one element to a line.
fn members(t: &Tags, out: &mut String, v: &Value) {
    let line = if t.lines { "\n" } else { "" };
    match v {
        Value::Object(m) => {
            for (i, (k, v)) in m.iter().enumerate() {
                if i > 0 {
                    out.push_str(line);
                }
                let raw = key_out(t, k);
                let head = format!("{}{raw}", t.name_open);
                let (open, empty) = (
                    format!("{head}{}", t.name_close),
                    format!("{head}{}", t.name_empty),
                );
                element(t, out, &open, &t.closer(&raw), &empty, v);
            }
        }
        Value::Array(a) => {
            for (i, v) in a.iter().enumerate() {
                if i > 0 {
                    out.push_str(line);
                }
                element(t, out, t.item_open, t.item_close, t.item_empty, v);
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
        members(&Tags::of(g), &mut out, &c.arguments);
        out.push('\n');
    }
    out.push_str(g.call_close());
    Ok(out)
}

/// A reply as elements: an object its named values, a list its items, one text that text.
pub(super) fn reply(t: &Tags, v: &Value) -> String {
    match v {
        Value::Object(_) | Value::Array(_) => {
            let mut out = String::new();
            members(t, &mut out, v);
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
    /// Another call opens where the call's own closer belongs. Inside a value of it, the same
    /// may be a call the value quotes.
    Next,
}

/// One walk over a call's elements.
struct Walk<'t> {
    g: &'t Tags<'t>,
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
    fn new(g: &'t Tags<'t>, text: &'t str, at: usize) -> Self {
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
            .reserved
            .iter()
            .filter_map(|t| self.rest().find(t))
            .min()
            .map_or(self.text.len(), |o| self.at + o)
    }

    fn fault(&mut self, text: &'static str, values: &[(&str, &str)]) {
        let g = self.g;
        let marked_close = mark(&g.reserved, g.close);
        let mut all: Vec<(&str, &str)> = values.to_vec();
        all.extend([
            ("argument_open", g.name_open),
            ("name_close", g.name_close),
            ("argument_close", g.close),
            ("argument_close_marked", marked_close.as_str()),
        ]);
        self.faults.push(fill(text, &all));
    }

    /// The name of the opener just begun, as written, and whether it closes itself.
    fn name(&mut self, tag: &str) -> Result<(&'t str, bool), Stop> {
        let rest = self.rest();
        let call = tag == self.g.call_open;
        let close = if call {
            self.g.call_name_close
        } else {
            self.g.name_close
        };
        let ends = [(close, false), (self.g.name_empty, true)];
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
        if (raw.is_empty() && call) || raw.contains(['"', '<', '>', '\n']) {
            self.opener_fault(tag);
            return Err(Stop::Lost);
        }
        self.at += o + len;
        Ok((raw, empty))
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
        if g.at_name(self.rest()) {
            return self.members(path, close, Kind::Named, depth);
        }
        if g.at_item(self.rest()) {
            return self.members(path, close, Kind::Items, depth);
        }
        self.at = from;
        let rest = self.rest();
        let end = rest.find(close);
        // a call or a named value begun, or the call's end, before the closer: it is missing
        let broken = [g.call_open, g.call_close, g.name_open]
            .into_iter()
            .filter_map(|t| rest[..end.unwrap_or(rest.len())].find(t))
            .min();
        match (broken, end) {
            // the closer itself, still coming
            (Some(o), None) if close.starts_with(&rest[o..]) => Err(Stop::End),
            (Some(o), _) => {
                self.at += o;
                self.fault(texts::FAULT_NOT_CLOSED, &[("path", path), ("close", close)]);
                Err(Stop::Lost)
            }
            (None, Some(e)) => {
                self.at += e + close.len();
                if !g.null.is_empty() && &rest[..e] == g.null {
                    return Ok(Value::Null);
                }
                Ok(Value::String(text_in(g, &rest[..e])))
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
            let got = if g.at_name(rest) {
                self.at += g.name_open.len();
                let (raw, empty) = self.name(g.name_open)?;
                let key = name_in(raw);
                let at = if path.is_empty() {
                    key.clone()
                } else {
                    format!("{path}.{key}")
                };
                let v = if empty {
                    Value::Null
                } else {
                    self.value(&at, &g.closer(raw), depth + 1)?
                };
                if kind == Kind::Named && named.insert(key, v).is_some() {
                    self.fault(texts::FAULT_TWICE, &[("path", &at)]);
                }
                Kind::Named
            } else if self.eat(g.item_empty) {
                items.push(Value::Null);
                Kind::Items
            } else if self.eat(g.item_open) {
                let at = format!("{path}[{}]", items.len());
                let v = self.value(&at, g.item_close, depth + 1)?;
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
        if [g.item_open, g.item_close, g.call_open, g.call_close, close]
            .iter()
            .chain(&g.reserved)
            .any(|t| t.len() > rest.len() && t.starts_with(rest))
        {
            return Stop::End;
        }
        if rest.starts_with(g.call_close) || rest.starts_with(g.call_open) {
            self.fault(
                texts::FAULT_NOT_CLOSED,
                &[("path", holder), ("close", close)],
            );
            return if rest.starts_with(g.call_open) && close == g.call_close {
                Stop::Next
            } else {
                Stop::Lost
            };
        }
        if let Some(tag) = [g.close_stem(), g.item_close]
            .into_iter()
            .find(|t| rest.starts_with(*t))
        {
            self.fault(texts::FAULT_STRAY_CLOSER, &[("tag", tag)]);
            return Stop::Lost;
        }
        let stem = g.name_open.split(' ').next().unwrap_or_default();
        if rest.starts_with(stem) {
            self.opener_fault("");
            return Stop::Lost;
        }
        let text = rest[..self.next_tag() - self.at].trim();
        let text: String = text.chars().take(SHOWN).collect();
        self.fault(
            texts::FAULT_TEXT_BETWEEN,
            &[("path", holder), ("text", &text)],
        );
        Stop::Lost
    }
}

/// The named values `text` starts with and no call opener stands before, the closer of a
/// call after them taken too: what they hold and where they end.
pub(super) fn bare(g: &Tags, text: &str) -> (Map<String, Value>, usize) {
    let mut args = Map::new();
    let mut w = Walk::new(g, text, 0);
    let mut end = 0usize;
    loop {
        w.space();
        if !g.at_name(w.rest()) || !w.eat(g.name_open) {
            break;
        }
        let Ok((raw, empty)) = w.name(g.name_open) else {
            break;
        };
        let key = name_in(raw);
        let v = if empty {
            Value::Null
        } else {
            match w.value(&key, &g.closer(raw), 1) {
                Ok(v) => v,
                Err(_) => break,
            }
        };
        args.insert(key, v);
        end = w.at;
    }
    if let Some(after) = text[end..].trim_start().strip_prefix(g.call_close) {
        end = text.len() - after.len();
    }
    (args, end)
}

/// `routing` and `payload` of `call` when one is written as JSON text: the fault that says
/// so, and the call with what the text holds.
fn json_inside(g: &Tags, call: &Call) -> Option<(String, Vec<Call>)> {
    let args = call.arguments.as_object()?;
    let mut fixed = args.clone();
    let mut why = Vec::new();
    let mut whole = true;
    for key in g.objects {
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
                ("argument_open", g.name_open),
                ("name_close", g.name_close),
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
fn own_end(g: &Tags, text: &str, from: usize) -> Option<usize> {
    let (mut at, mut open) = (from, 1usize);
    loop {
        let shut = at + text[at..].find(g.call_close)?;
        open += text[at..shut].matches(g.call_open).count();
        open -= 1;
        at = shut + g.call_close.len();
        if open == 0 {
            return Some(at);
        }
    }
}

/// [`own_end`] for a call whose text names the opener of a call and closes none: the first
/// closer of a call that stands after a value of this one closed. A whole call on the way is quoted in
/// a value: it is stepped over.
fn end_past_mentions(g: &Tags, text: &str, from: usize) -> Option<usize> {
    let mut at = from;
    loop {
        let shut = at + text[at..].find(g.call_close)?;
        if let Some(open) = text[at..shut].find(g.call_open).map(|o| at + o) {
            let mut w = Walk::new(g, &text[open..], g.call_open.len());
            let read = match w.name(g.call_open) {
                Ok((_, true)) => Ok(()),
                Ok((_, false)) => {
                    let (mut named, mut items) = (Map::new(), Vec::new());
                    w.each("", g.call_close, Kind::Named, 0, &mut named, &mut items)
                }
                Err(stop) => Err(stop),
            };
            at = open
                + match read {
                    Ok(()) => w.at,
                    Err(Stop::End) => return None,
                    Err(_) => g.call_open.len(),
                };
            continue;
        }
        let before = text[at..shut].trim_end();
        at = shut + g.call_close.len();
        // more values closed than opened: they are the call's own, not a broken call's it quotes
        let closed = before.matches(g.close).count() > before.matches(g.name_open).count();
        if closed && before.ends_with(g.close) {
            return Some(at);
        }
    }
}

/// The call block `text` opens with: where it ends, and what it holds.
pub(super) fn block(g: &Tags, text: &str) -> (usize, What) {
    let mut w = Walk::new(g, text, g.call_open.len());
    let (mut named, mut items) = (Map::new(), Vec::new());
    let mut tool = String::new();
    let read = match w.name(g.call_open) {
        Ok((name, true)) => {
            tool = name_in(name);
            Ok(())
        }
        Ok((name, false)) => {
            tool = name_in(name);
            w.each("", g.call_close, Kind::Named, 0, &mut named, &mut items)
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
        Err(Stop::Next) => {
            let end = own_end(g, text, w.at).unwrap_or(w.at);
            (end, What::Fault(faults, Vec::new()))
        }
        Err(Stop::Lost) => {
            match own_end(g, text, w.at).or_else(|| end_past_mentions(g, text, w.at)) {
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
        holds: super::Holds::Elements,
        reader: Reader::Blocks(Blocks {
            openers: vec![g.call_open()],
            closers: Tags::of(g).closers(),
            ahead: String::new(),
            block: Box::new(move |text| vec![block(&Tags::of(g), text)]),
        }),
        calls: Box::new(move |calls| {
            calls
                .iter()
                .map(|c| one(g, c))
                .collect::<Result<Vec<_>, _>>()
                .map(|v| v.join("\n"))
        }),
        reply: Box::new(move |v| Ok(reply(&Tags::of(g), v))),
        value: Box::new(move |v| reply(&Tags::of(g), v)),
        value_in: Box::new(move |text| {
            let at = text.find(g.argument_open())?;
            Some(bare(&Tags::of(g), &text[at..]).0)
        }),
    }
}
