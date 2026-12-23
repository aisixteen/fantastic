//! WHAT A TEXT HOLDS (#1313): the parts a dialect reads in what a model wrote, whole or
//! still coming, and the ones it writes for the model. Everything asked about a text (where
//! a call starts and ends, whether one is still open, what is broken, what stands in code
//! or thinking and is only shown) is asked of its parts, never of its markup.

use super::markup::{self, OpenTag};
use super::{native, scan, strays, Body, Call};
use crate::grammar::Grammar;
use crate::model_format::fill;
use crate::model_format::texts::{FAULT_NO_OPENER, FAULT_OPENER_WRONG};

/// The bytes `start..end` of a text.
pub type Span = (usize, usize);

/// One stretch of a text. The parts of a text cover it whole, in written order.
#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    /// Its first byte.
    pub start: usize,
    /// The byte past its last.
    pub end: usize,
    /// What it holds.
    pub what: What,
    /// The marker of a call block put around it, when it is a call written inside one.
    pub within: Option<Span>,
}

/// What a part holds.
#[derive(Debug, Clone, PartialEq)]
pub enum What {
    /// Prose, and whatever stands in it: a call shown in code is text.
    Text,
    /// The model's thinking, its markers included; a call in it is thinking.
    Thought,
    /// A block of whole calls, as our JSON.
    Calls(Vec<Call>),
    /// A call that cannot be read: why, and the call it was meant as when that is known.
    Fault(String, Vec<Call>),
    /// A call begun and not ended where the text ends: why it does not read, and the call
    /// as far as it was read.
    Open(String, Vec<Call>),
    /// Something meant as a call that is none of this dialect, and the calls it holds
    /// when they read.
    Foreign(Foreign, Vec<Call>),
}

/// What a call that is none of the dialect's is written as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Foreign {
    /// A call of the form rows are stored in, in a chat of another dialect.
    Ours,
    /// A call block of another form.
    Form,
    /// A JSON object that names a tool in another shape.
    Shape,
    /// A call's arguments with no call around them.
    Bare,
    /// The end of a call, or of a value in one, that no call before it opened.
    Closer,
    /// A marker that opens a call block and holds no call.
    Wrapper,
}

/// What a dialect writes for the model.
#[derive(Debug, Clone, Copy)]
pub enum Say<'a> {
    /// A text, byte for byte.
    Text(&'a str),
    /// A run of calls: one turn.
    Calls(&'a [Call]),
    /// The value a call was answered with.
    Reply(&'a serde_json::Value),
}

impl Part {
    pub(super) fn new((start, end): Span, what: What) -> Self {
        Self {
            start,
            end,
            what,
            within: None,
        }
    }

    /// Whether it is a call of the dialect or was meant as one.
    #[must_use]
    pub fn is_call(&self) -> bool {
        !matches!(self.what, What::Text | What::Thought)
    }
}

/// A dialect whose calls stand in blocks between marks of its own.
pub(super) struct Blocks {
    /// What opens a block.
    pub openers: Vec<&'static str>,
    /// What closes a block, and each value in one: a call holds every one of them.
    pub closers: Vec<&'static str>,
    /// What stands before the tool's name where a block says it ahead of its opener (empty:
    /// it does not).
    pub ahead: String,
    /// Reads the block a text opens with: what its pieces hold and where each ends. They
    /// cover the block from its first byte to its end.
    pub block: Box<BlockFn>,
}

pub(super) type BlockFn = dyn Fn(&str) -> Vec<(usize, What)> + Send + Sync;

/// `text` with stretches of it blanked: every byte keeps its place, a new line stays.
pub(super) struct Mask(Vec<u8>);

impl Mask {
    pub(super) fn of(text: &str) -> Self {
        Self(text.as_bytes().to_vec())
    }

    /// Blanks `start..end`, both ends between chars.
    pub(super) fn blank(&mut self, (start, end): Span) {
        for b in &mut self.0[start..end] {
            if *b != b'\n' {
                *b = b' ';
            }
        }
    }

    pub(super) fn text(&self) -> &str {
        std::str::from_utf8(&self.0).expect("whole chars are blanked")
    }
}

/// The next place of a pattern, looked for once per stretch of the text.
struct Next<'p> {
    pat: &'p str,
    at: Option<usize>,
    over: bool,
}

impl<'p> Next<'p> {
    fn of(pat: &'p str) -> Self {
        Self {
            pat,
            at: None,
            over: false,
        }
    }

    /// The first one at or after `from` (which never goes back).
    fn after(&mut self, text: &str, from: usize) -> Option<usize> {
        if !self.over && self.at.is_none_or(|a| a < from) {
            self.at = text[from..].find(self.pat).map(|o| from + o);
            self.over = self.at.is_none();
        }
        self.at.filter(|_| !self.over)
    }
}

/// One marker of a call block in a text.
#[derive(Debug, Clone, Copy)]
struct Mark<'g> {
    at: usize,
    open: &'g str,
    close: &'g str,
    /// It opens a block of the dialect that reads.
    own: bool,
    /// It opens a thought of a bundled template, never a call block.
    thought: bool,
}

/// The markers of every call form in `text`, in order; of two that start together the
/// longer one.
fn marks<'g>(g: &'g Grammar, own: &[&str], text: &str) -> Vec<Mark<'g>> {
    let mut out: Vec<Mark<'g>> = Vec::new();
    for (open, close) in native::native_blocks(g) {
        out.extend(text.match_indices(open).map(|(at, _)| Mark {
            at,
            open,
            close,
            own: own.contains(&open),
            thought: false,
        }));
    }
    for (open, close) in native::thought_tags().filter(|(o, _)| *o != g.think_open()) {
        out.extend(text.match_indices(open).map(|(at, _)| Mark {
            at,
            open,
            close,
            own: false,
            thought: true,
        }));
    }
    out.sort_by_key(|m| (m.at, std::cmp::Reverse(m.open.len())));
    // a marker inside a longer one is no marker of its own
    let mut from = 0usize;
    out.retain(|m| {
        let keep = m.at >= from;
        if keep {
            from = m.at + m.open.len();
        }
        keep
    });
    out
}

/// A marker put around calls: until where.
struct Around<'g> {
    span: Span,
    close: &'g str,
    until: Option<usize>,
}

/// Reads `text` in the block dialect `form` (its id `id`): one walk, left to right; what
/// opens first wins. Outside a call a code fence, a backtick span or thinking opens, and
/// what is in it is no call; inside a call nothing of that counts.
pub(super) fn read(id: &str, g: &'static Grammar, form: &Blocks, text: &str) -> Vec<Part> {
    let from = markup::stray_end(g, text);
    let mut mask = Mask::of(text);
    let mut parts: Vec<Part> = Vec::new();
    if from > 0 {
        parts.push(Part::new((0, from), What::Thought));
        mask.blank((0, from));
    }
    let marks = marks(g, &form.openers, text);
    let (mut tick, mut tilde) = (Next::of("`"), Next::of("~~~"));
    let mut think = Next::of(g.think_open());
    let mut around: Vec<Around<'_>> = Vec::new();
    // a whole call of our JSON form with no opener of `form` before it: what its values hold
    // is no code, no thought and no marker
    let bare: Vec<Span> = scan(g, text)
        .into_iter()
        .filter(|f| matches!(f.body, Body::Call(_)))
        .map(|f| (f.start, f.end))
        .collect();
    let (mut i, mut m, mut b) = (from, 0usize, 0usize);
    loop {
        while marks.get(m).is_some_and(|k| k.at < i) {
            m += 1;
        }
        let mark = marks.get(m).copied();
        let first = [
            mark.map(|k| k.at),
            tick.after(text, i),
            tilde.after(text, i),
            think.after(text, i),
        ]
        .into_iter()
        .flatten()
        .min();
        let Some(at) = first else { break };
        while bare.get(b).is_some_and(|c| c.1 <= at) {
            b += 1;
        }
        if let Some((_, end)) = bare.get(b).filter(|c| c.0 >= i && c.0 <= at) {
            i = *end;
            continue;
        }
        if text[at..].starts_with(g.think_open()) {
            let body = at + g.think_open().len();
            let end = text[body..]
                .find(g.think_close())
                .map_or(text.len(), |c| body + c + g.think_close().len());
            parts.push(Part::new((at, end), What::Thought));
            mask.blank((at, end));
            i = end;
            continue;
        }
        let Some(k) = mark.filter(|k| k.at == at) else {
            // code: a fence at the start of a line, else a span
            let end = markup::fence_end(text, at).or_else(|| {
                text[at..].starts_with('`').then(|| {
                    let skip = marks[m..].iter().map(|k| (k.at, k.open, k.close));
                    markup::span_end(text, at, skip)
                })?
            });
            match end {
                Some(end) => {
                    mask.blank((at, end));
                    i = end;
                }
                None => {
                    let c = text.as_bytes()[at];
                    i = at + text[at..].bytes().take_while(|b| *b == c).count();
                }
            }
            continue;
        };
        if k.own {
            let within = around
                .iter()
                .find(|a| a.until.is_none_or(|u| u >= at))
                .map(|a| a.span);
            let mut start = ahead(&form.ahead, &text[i..at]).map_or(at, |o| i + o);
            mask.blank((start, at));
            // a block a call was read of is this form's: what is left of it is no other's
            let mut ours = false;
            for (end, what) in (form.block)(&text[at..]) {
                // a block no call reads in: another family's, whose blocks open alike
                let what = match what {
                    What::Fault(why, calls) if calls.is_empty() && !ours => {
                        match calls_of_another(id, g, k.open, &text[at..at + end]) {
                            c if c.is_empty() => What::Fault(why, c),
                            c => What::Foreign(Foreign::Form, c),
                        }
                    }
                    What::Calls(calls) if calls.iter().all(|c| g.tool_id(&c.name).is_none()) => {
                        match read_by_another(id, g, k.open, &text[at..at + end]) {
                            Some(c) => What::Foreign(Foreign::Form, c),
                            None => What::Calls(calls),
                        }
                    }
                    what => what,
                };
                ours |= matches!(what, What::Calls(_));
                let mut part = Part::new((start, at + end), what);
                part.within = within;
                start = part.end;
                parts.push(part);
            }
            mask.blank((at, start));
            i = start;
            // a closer read inside the block closes nothing around it
            for a in &mut around {
                if a.until.is_some_and(|u| u >= at && u < start) {
                    a.until = text[start..].find(a.close).map(|c| start + c);
                }
            }
            continue;
        }
        let body = at + k.open.len();
        let until = text[body..].find(k.close).map(|c| body + c);
        let holds = marks[m..]
            .iter()
            .find(|n| n.own && n.at >= body)
            .is_some_and(|n| until.is_none_or(|u| n.at < u));
        // the whole of it another family's block, that holds an opener like ours
        let theirs = until
            .filter(|_| holds && !k.thought)
            .map(|u| u + k.close.len())
            .and_then(|end| Some((end, read_by_another(id, g, k.open, &text[at..end])?)));
        if let Some((end, calls)) = theirs {
            parts.push(Part::new((at, end), What::Foreign(Foreign::Form, calls)));
            mask.blank((at, end));
            i = end;
            continue;
        }
        if holds {
            around.push(Around {
                span: (at, body),
                close: k.close,
                until,
            });
            mask.blank((at, body));
            i = body;
            continue;
        }
        let span = foreign(id, g, text, &k, until, &mut parts);
        if let Some((start, end)) = span {
            if !matches!(
                parts.last().map(|p| &p.what),
                Some(What::Foreign(Foreign::Wrapper, _))
            ) {
                mask.blank((start, end));
            }
            i = end;
        } else {
            i = body;
        }
    }
    let left = mask.text();
    // a call of our own JSON form in the prose
    let ours: Vec<Part> = scan(g, left)
        .into_iter()
        .map(|f| {
            let calls = match f.body {
                Body::Call(c) => vec![c],
                _ => Vec::new(),
            };
            Part::new((f.start, f.end), What::Foreign(Foreign::Ours, calls))
        })
        .collect();
    strays::add(g, text, left, &ours, &mut parts);
    let around = |at: usize| around.iter().any(|a| a.until == Some(at));
    let mut rest = Mask::of(left);
    for p in ours {
        match unopened(form, left, &p, &around) {
            Some(read) => {
                rest.blank((read[0].start, read[1].end));
                parts.extend(read);
            }
            // an opener written wrong before it is the call's too
            None => parts.push(Part {
                start: p.start - begun(form, &left[..p.start]).map_or(0, |(n, _)| n),
                ..p
            }),
        }
    }
    parts.extend(strays::closers(&form.closers, rest.text(), &around));
    whole(text, parts)
}

/// The opener of `form` that `before`, the text ahead of a call, ends with begun and not ended
/// (`<call`) or with another mark in its last char's place (`<call=`): how many bytes of
/// `before` are its, and the opener it was meant as.
fn begun<'f>(form: &'f Blocks, before: &str) -> Option<(usize, &'f str)> {
    form.openers.iter().find_map(|open| {
        let cut = (2..open.len())
            .rev()
            .filter_map(|n| open.get(..n))
            .find(|o| before.ends_with(o))
            .map(str::len);
        let wrong = || {
            let head = before.trim_end();
            let last = head.chars().next_back().filter(|c| !c.is_alphanumeric())?;
            let mut stem = open.trim_end().chars();
            stem.next_back()?;
            let stem = stem.as_str();
            let at = head.len() - last.len_utf8();
            (stem.len() > 2 && head[..at].ends_with(stem)).then(|| before.len() - at + stem.len())
        };
        cut.or_else(wrong).map(|n| (n, *open))
    })
}

/// The call `p` of our JSON form, when a closer of `form` that ends no marker `around` it
/// follows it and the two are a block of the form once its opener stands before them: the
/// call, and what is told of its opener, at what is there of it or else at the closer.
fn unopened(
    form: &Blocks,
    left: &str,
    p: &Part,
    around: &dyn Fn(usize) -> bool,
) -> Option<[Part; 2]> {
    let at = p.end + left[p.end..].len() - left[p.end..].trim_start().len();
    let close = form.closers.iter().find(|c| left[at..].starts_with(**c))?;
    let end = at + close.len();
    if around(at) {
        return None;
    }
    form.openers.iter().find_map(|open| {
        let block = format!("{open}{}", &left[p.start..end]);
        let mut pieces = (form.block)(&block).into_iter();
        let (Some((_, What::Calls(calls))), None) = (pieces.next(), pieces.next()) else {
            return None;
        };
        if let Some((n, meant)) = begun(form, &left[..p.start]) {
            let start = p.start - n;
            let wrote = left[start..p.start].trim_end();
            let tags = [("wrote", wrote), ("tag", meant.trim_end())];
            return Some([
                Part::new(
                    (start, p.start),
                    What::Fault(fill(FAULT_OPENER_WRONG, &tags), Vec::new()),
                ),
                Part::new((p.start, end), What::Calls(calls)),
            ]);
        }
        let why = fill(FAULT_NO_OPENER, &[("tag", open.trim_end())]);
        Some([
            Part::new((p.start, p.end), What::Calls(calls)),
            Part::new((p.end, end), What::Fault(why, Vec::new())),
        ])
    })
}

/// Reads `text` in our own JSON form: a call is a JSON value of the text itself.
pub(super) fn read_json(id: &str, g: &'static Grammar, text: &str) -> Vec<Part> {
    let mut found = markup::scan(g, text);
    let mut mask = Mask::of(text);
    let mut parts: Vec<Part> = Vec::new();
    let from = markup::stray_end(g, text);
    if from > 0 {
        parts.push(Part::new((0, from), What::Thought));
        mask.blank((0, from));
    }
    // a thought opens only outside every call: a file's text may hold a think marker
    let mut at = from;
    let ends = found
        .iter()
        .map(|s| (s.found.start, s.found.end))
        .chain([(text.len(), text.len())]);
    for (start, end) in ends {
        while let Some(o) = text.get(at..start).and_then(|t| t.find(g.think_open())) {
            let open = at + o;
            let body = open + g.think_open().len();
            let shut = text
                .get(body..start)
                .and_then(|t| t.find(g.think_close()))
                .map_or(start, |c| body + c + g.think_close().len());
            parts.push(Part::new((open, shut), What::Thought));
            mask.blank((open, shut));
            at = shut;
        }
        at = end;
    }
    for s in &found {
        mask.blank((s.found.start, s.found.end));
    }
    let left = markup::code_masked(g, mask.text());
    let mut mask = Mask::of(&left);
    let mut i = 0usize;
    for k in marks(g, &[], &left) {
        if k.at < i {
            continue;
        }
        let body = k.at + k.open.len();
        let until = left[body..].find(k.close).map(|c| body + c);
        let holds = found
            .iter()
            .find(|s| s.found.start >= body && until.is_none_or(|u| s.found.start < u));
        i = body;
        // a JSON object that is no call of ours, in the block of a family that reads it
        if let Some(s) = holds.filter(|s| matches!(s.found.body, Body::Bad(_))) {
            let end = until.map_or(s.found.end, |u| u + k.close.len());
            if let Some(calls) = read_by_another(id, g, k.open, &text[k.at..end]) {
                parts.push(Part::new((k.at, end), What::Foreign(Foreign::Form, calls)));
                found.retain(|s| s.found.start < k.at || s.found.start >= end);
                mask.blank((k.at, end));
                i = end;
                continue;
            }
        }
        if holds.is_some() {
            mask.blank((k.at, body));
            continue;
        }
        if let Some((start, end)) = foreign(id, g, text, &k, until, &mut parts) {
            if !matches!(
                parts.last().map(|p| &p.what),
                Some(What::Foreign(Foreign::Wrapper, _))
            ) {
                mask.blank((start, end));
            }
            i = end;
        }
    }
    let own: Vec<Part> = found
        .into_iter()
        .map(|s| {
            let what = match s.found.body {
                Body::Call(c) => What::Calls(vec![c]),
                Body::Bad(why) => What::Fault(why, Vec::new()),
                Body::Open => What::Open(
                    crate::model_format::texts::FAULT_CUT.to_string(),
                    Vec::new(),
                ),
            };
            Part {
                start: s.found.start,
                end: s.found.end,
                what,
                within: s.wrapper.map(|w: OpenTag| (w.start, w.end)),
            }
        })
        .collect();
    strays::add(g, text, mask.text(), &own, &mut parts);
    parts.extend(own);
    whole(text, parts)
}

/// Where `before`, the text ahead of an opener, starts to belong to its call: `mark` and one
/// word, up to its end.
fn ahead(mark: &str, before: &str) -> Option<usize> {
    let at = before.rfind(mark).filter(|_| !mark.is_empty())?;
    let name = &before[at + mark.len()..];
    (!name.is_empty() && !name.contains(char::is_whitespace)).then_some(at)
}

/// What the marker `k` of another dialect opens, when it holds no call of the reading one:
/// its block, to `until` where its closer stands, or a marker around nothing. Where the
/// part is, when it is one.
fn foreign(
    id: &str,
    g: &Grammar,
    text: &str,
    k: &Mark<'_>,
    until: Option<usize>,
    parts: &mut Vec<Part>,
) -> Option<Span> {
    let body = k.at + k.open.len();
    let empty = |u: usize| text[body..u].trim_start().starts_with(k.open);
    let tag = k.open.starts_with('<')
        && k.open.ends_with('>')
        && k.open[1..k.open.len() - 1]
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | ':' | '.' | '-'));
    let (span, what) = match until {
        Some(_) if k.thought => return None,
        Some(u) if text[body..u].trim().is_empty() => return None,
        // opened again before it is closed: nothing was written in it
        Some(u) if !(tag && empty(u)) => {
            let span = (k.at, u + k.close.len());
            let calls = calls_of_another(id, g, k.open, &text[span.0..span.1]);
            (span, What::Foreign(Foreign::Form, calls))
        }
        _ => {
            let span = (k.at, text.len());
            let calls = if k.thought {
                Vec::new()
            } else {
                calls_of_another(id, g, k.open, &text[span.0..])
            };
            let how = if tag && calls.is_empty() {
                Foreign::Wrapper
            } else {
                Foreign::Form
            };
            (span, What::Foreign(how, calls))
        }
    };
    parts.push(Part::new(span, what));
    Some(span)
}

/// The calls of `block`, which opens with the marker `open` of another dialect than `id`:
/// what that dialect reads in it, or the calls of our JSON form it holds.
fn calls_of_another(id: &str, g: &Grammar, open: &str, block: &str) -> Vec<Call> {
    read_by_another(id, g, open, block).unwrap_or_else(|| {
        scan(g, &block[open.len()..])
            .into_iter()
            .filter_map(|f| match f.body {
                Body::Call(c) => Some(c),
                _ => None,
            })
            .collect()
    })
}

/// The calls the first dialect but `id` that opens a block with `open` reads in `block`,
/// every one a tool of ours.
fn read_by_another(id: &str, g: &Grammar, open: &str, block: &str) -> Option<Vec<Call>> {
    let known = |calls: &[Call]| calls.iter().all(|c| g.tool_id(&c.name).is_some());
    super::ids()
        .into_iter()
        .filter(|other| *other != id)
        .map(super::by_id)
        .filter_map(super::Dialect::blocks)
        .filter(|form| form.openers.contains(&open))
        .find_map(|form| {
            let calls: Vec<Call> = (form.block)(block)
                .into_iter()
                .filter_map(|(_, what)| match what {
                    // a call written wrong is shown as the call it was meant as
                    What::Calls(calls) | What::Fault(_, calls) => Some(calls),
                    _ => None,
                })
                .flatten()
                .collect();
            (!calls.is_empty() && known(&calls)).then_some(calls)
        })
}

/// `parts` in written order, one ending where the next starts, the text between them text.
fn whole(text: &str, mut parts: Vec<Part>) -> Vec<Part> {
    parts.retain(|p| p.end > p.start);
    parts.sort_by_key(|p| p.start);
    let mut out: Vec<Part> = Vec::with_capacity(parts.len() * 2 + 1);
    let mut at = 0usize;
    for i in 0..parts.len() {
        let mut p = parts[i].clone();
        if p.start < at {
            continue;
        }
        // an open end reaches no further than the next call
        if let Some(next) = parts[i + 1..].iter().find(|n| n.start > p.start) {
            let own = matches!(next.what, What::Calls(_) | What::Fault(..) | What::Open(..));
            if own && next.start < p.end {
                p.end = next.start;
            }
        }
        if p.start > at {
            out.push(Part::new((at, p.start), What::Text));
        }
        at = p.end;
        out.push(p);
    }
    if at < text.len() {
        out.push(Part::new((at, text.len()), What::Text));
    }
    out
}
