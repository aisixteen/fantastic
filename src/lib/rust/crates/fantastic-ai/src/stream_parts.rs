//! Streaming parts — a model's output split into PARTS as it is written.
//!
//! The provider streams raw text; this splitter reads it incrementally and yields part
//! lifecycle events:
//!
//! ```text
//! Start(part)          a part opened — {stream_id, kind}
//! Delta(part, text)    text of that part as it arrives
//! End(part, ok)        the part closed (`</think>`, or the pass ended on text);
//!                      `ok` is `None`
//! Abort(part, why)     the part never closed: the pass ended, was cut, or was stopped
//! ```
//!
//! Kinds: `text` (prose, a call's own text included: the live stream shows TEXT only,
//! #854) and `thinking` (inside `<think>`). A call written inside a thought is thinking
//! text, never a call.
//!
//! It is ANIMATION, never action: nothing here dispatches. A call is read once, when the
//! answer is whole ([`crate::model_format::read`]).

use crate::dialect::{self, Body};
use fantastic_bundle::py_strip;
use serde_json::{json, Map, Value};

/// The reason [`PartSplitter::finish`] aborts with by default.
pub const NO_CLOSE_TAG: &str = "no_close_tag";

/// What a part is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PartKind {
    /// Prose.
    Text,
    /// Inside `<think>`.
    Thinking,
}

impl PartKind {
    /// The wire spelling — the `kind` string.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Thinking => "thinking",
        }
    }
}

/// One part — the part dict `{stream_id, kind}`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    /// `<source>:<8 hex>`.
    pub stream_id: String,
    /// text | thinking.
    pub kind: PartKind,
}

impl Part {
    /// The part minus its `stream_id`, in key order — what `part_start`
    /// carries after its `type`.
    #[must_use]
    pub fn head(&self) -> Map<String, Value> {
        let mut m = Map::new();
        m.insert("kind".to_string(), json!(self.kind.as_str()));
        m
    }
}

/// One part lifecycle event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PartEvent {
    /// A part opened.
    Start(Part),
    /// Text of that part as it arrives.
    Delta(Part, String),
    /// The part closed. The info: `None` for text/thinking (`{}`).
    End(Part, Option<bool>),
    /// The part never closed; the string is why.
    Abort(Part, String),
}

impl PartEvent {
    /// The part this event is about.
    #[must_use]
    pub fn part(&self) -> &Part {
        match self {
            Self::Start(p) | Self::Delta(p, _) | Self::End(p, _) | Self::Abort(p, _) => p,
        }
    }
}

/// How many trailing bytes of `buf` could be the start of one of `tags` — held
/// back until the next chunk says whether they are markup or prose. The tags are
/// ASCII, so a matching tail is ASCII and always a char boundary.
fn held_tail(buf: &str, tags: &[&str]) -> usize {
    let b = buf.as_bytes();
    let mut best = 0;
    for tag in tags {
        let t = tag.as_bytes();
        for n in (1..=(t.len() - 1).min(b.len())).rev() {
            if t.starts_with(&b[b.len() - n..]) {
                best = best.max(n);
                break;
            }
        }
    }
    best
}

/// Feed it chunks; it returns part events. One per model pass.
#[derive(Debug)]
pub struct PartSplitter {
    source: String,
    /// Unconsumed text.
    buf: String,
    in_think: bool,
    /// The open text/thinking part (an index into `parts`).
    part: Option<usize>,
    /// Whitespace that arrived while no prose part was open: it opens no part alone,
    /// and leads the next prose part, so the parts do not depend on where the stream
    /// was chunked (#766, S17). A thought part drops it.
    lead_ws: String,
    /// Every part opened, in order.
    pub parts: Vec<Part>,
    /// STOPPED is terminal: the stop runs while the pass's own task is still
    /// alive, so a chunk the provider already handed over may still be fed — it
    /// opens no part after the aborts (`PartSplitter._stopped`).
    stopped: bool,
}

impl PartSplitter {
    /// A splitter for one pass of agent `source`.
    #[must_use]
    pub fn new(source: &str) -> Self {
        Self {
            source: source.to_string(),
            buf: String::new(),
            in_think: false,
            part: None,
            lead_ws: String::new(),
            parts: Vec::new(),
            stopped: false,
        }
    }

    // ── public ──

    /// The next chunk of the stream.
    pub fn feed(&mut self, chunk: &str) -> Vec<PartEvent> {
        if self.stopped {
            return Vec::new();
        }
        self.buf.push_str(chunk);
        let mut out = Vec::new();
        while self.step(&mut out) {}
        out
    }

    /// The pass ended: flush prose, END an open text part, ABORT an open thought
    /// (a thought that never closed).
    pub fn finish(&mut self) -> Vec<PartEvent> {
        self.finish_because(NO_CLOSE_TAG)
    }

    /// [`Self::finish`] with the abort reason named.
    pub fn finish_because(&mut self, why: &str) -> Vec<PartEvent> {
        if self.stopped {
            return Vec::new();
        }
        let mut out = Vec::new();
        if !self.buf.is_empty() {
            let rest = std::mem::take(&mut self.buf);
            self.text(&mut out, &rest);
        }
        if let Some(pi) = self.part.take() {
            let p = self.parts[pi].clone();
            if p.kind == PartKind::Thinking {
                out.push(PartEvent::Abort(p, why.to_string()));
            } else {
                out.push(PartEvent::End(p, None));
            }
        }
        out
    }

    /// Stopped mid-stream: every open part ABORTS (nothing is half-ended), and
    /// nothing fed after opens another.
    pub fn stop(&mut self, why: &str) -> Vec<PartEvent> {
        self.stopped = true;
        let mut out = Vec::new();
        if let Some(pi) = self.part.take() {
            out.push(PartEvent::Abort(self.parts[pi].clone(), why.to_string()));
        }
        self.buf.clear();
        out
    }

    /// Inside an unclosed `<think>`.
    #[must_use]
    pub fn in_think(&self) -> bool {
        self.in_think
    }

    // ── internals ──

    fn new_part(&mut self, kind: PartKind) -> usize {
        if kind != PartKind::Text {
            self.lead_ws.clear();
        }
        let hex: String = crate::helpers::os_random(4)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        self.parts.push(Part {
            stream_id: format!("{}:{hex}", self.source),
            kind,
        });
        self.parts.len() - 1
    }

    /// Prose or thought.
    fn text(&mut self, out: &mut Vec<PartEvent>, text: &str) {
        if text.is_empty() {
            return;
        }
        let kind = if self.in_think {
            PartKind::Thinking
        } else {
            PartKind::Text
        };
        let (pi, text) = match self.part {
            Some(pi) => (pi, text.to_string()),
            None => {
                if kind == PartKind::Text && py_strip(text).is_empty() {
                    // whitespace between parts is not a part; it leads the next prose
                    self.lead_ws.push_str(text);
                    return;
                }
                let lead = std::mem::take(&mut self.lead_ws);
                let pi = self.new_part(kind);
                self.part = Some(pi);
                out.push(PartEvent::Start(self.parts[pi].clone()));
                let text = if kind == PartKind::Text {
                    lead + text
                } else {
                    text.to_string()
                };
                (pi, text)
            }
        };
        out.push(PartEvent::Delta(self.parts[pi].clone(), text));
    }

    fn close_text_part(&mut self, out: &mut Vec<PartEvent>) {
        if let Some(pi) = self.part.take() {
            out.push(PartEvent::End(self.parts[pi].clone(), None));
        }
    }

    /// The earliest of `tags` in the buffer, `(index, tag)`.
    fn first_hit<'t>(&self, tags: &[&'t str]) -> Option<(usize, &'t str)> {
        tags.iter()
            .filter_map(|t| self.buf.find(t).map(|i| (i, *t)))
            .min()
    }

    fn step(&mut self, out: &mut Vec<PartEvent>) -> bool {
        // Look for the next markup that changes the part: the thinking boundary.
        let g = crate::grammar::Grammar::shipped();
        let opens: &[&str] = if self.in_think {
            &[g.think_close()]
        } else {
            &[g.think_open()]
        };
        let Some((i, tag)) = self.first_hit(opens) else {
            let cut = self.buf.len() - held_tail(&self.buf, opens);
            let prose = self.buf[..cut].to_string();
            self.text(out, &prose);
            self.buf.drain(..cut);
            return false;
        };
        let before = self.buf[..i].to_string();
        self.text(out, &before);
        self.close_text_part(out);
        self.in_think = tag == g.think_open();
        self.buf.drain(..i + tag.len());
        if self.in_think {
            // THE THOUGHT OPENS AT ITS MARKER (#973): a model thinking with no text to show
            // (its display off) is seen thinking until its `</think>`
            let pi = self.new_part(PartKind::Thinking);
            self.part = Some(pi);
            out.push(PartEvent::Start(self.parts[pi].clone()));
        }
        true
    }
}

/// What a text shows to a reader: its prose and thinking, every call of OUR form left out
/// (a call is not prose); and the lines that name each call not sent
/// (`[a send call to notes was not sent]`).
fn prose_and_unsent(text: &str) -> (String, Vec<String>) {
    let g = crate::grammar::Grammar::shipped();
    let (target_id, to) = (
        format!("/{}/{}", g.key("routing"), g.route("target_id")),
        format!("/{}/{}", g.key("routing"), g.route("to")),
    );
    let (mut prose, mut lines, mut at) = (String::new(), Vec::new(), 0usize);
    for f in dialect::scan(g, text) {
        prose.push_str(&text[at..f.start]);
        at = f.end;
        let (name, to) = match &f.body {
            Body::Call(c) => (
                c.name.clone(),
                c.arguments
                    .pointer(&target_id)
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .or_else(|| {
                        c.arguments.pointer(&to).and_then(Value::as_array).map(|a| {
                            a.iter()
                                .filter_map(Value::as_str)
                                .collect::<Vec<_>>()
                                .join(", ")
                        })
                    })
                    .filter(|t| !t.is_empty()),
            ),
            Body::Open => {
                let held = &text[f.start..];
                (
                    field_of(held, g.key("name")).unwrap_or_else(|| "call".to_string()),
                    field_of(held, g.route("target_id")),
                )
            }
            Body::Bad(_) => continue,
        };
        lines.push(unsent(&name, to));
    }
    prose.push_str(&text[at..]);
    (prose, lines)
}

/// The line that names a call as not sent.
fn unsent(name: &str, to: Option<String>) -> String {
    use crate::model_format::texts::{CUT_CALLER, CUT_UNSENT};
    crate::model_format::fill(
        CUT_UNSENT,
        &[
            ("name", name),
            ("to", &to.unwrap_or_else(|| CUT_CALLER.to_string())),
        ],
    )
}

/// The line naming the call a model's OWN dialect wrote and was cut off in: its tool and its
/// target, of the call as far as it was read (`begun`), else as `held` (its text) names them.
#[must_use]
pub(crate) fn unsent_line(held: &str, begun: Option<&dialect::Call>) -> String {
    let g = crate::grammar::Grammar::shipped();
    let target = format!("/{}/{}", g.key("routing"), g.route("target_id"));
    let name = begun
        .map(|c| c.name.clone())
        .or_else(|| field_of(held, g.key("name")))
        .unwrap_or_else(|| "call".to_string());
    let to = begun
        .and_then(|c| c.arguments.pointer(&target)?.as_str())
        .map(str::to_string)
        .or_else(|| field_of(held, g.route("target_id")));
    unsent(&name, to)
}

/// The text of the string `"key": "…"` in a call cut off before its end, when it was
/// written whole.
fn field_of(held: &str, key: &str) -> Option<String> {
    let at = held.find(&format!("\"{key}\""))? + key.len() + 2;
    let rest = held[at..]
        .trim_start()
        .strip_prefix(':')?
        .trim_start()
        .strip_prefix('"')?;
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

/// The visible text a splitter reads of `text`, and whether it ends inside a thought.
fn visible_of(prose: &str) -> (String, bool) {
    let mut splitter = PartSplitter::new("marker");
    let events = splitter.feed(prose);
    let visible: String = events
        .iter()
        .filter_map(|ev| match ev {
            PartEvent::Delta(p, t) if p.kind == PartKind::Text => Some(t.as_str()),
            _ => None,
        })
        .collect();
    (py_strip(&visible).to_string(), splitter.in_think())
}

/// The head line of a cut marker: `[why]`.
#[must_use]
pub(crate) fn cut_head(why: &str) -> String {
    format!("[{why}]")
}

/// Whether the row text `text` is a cut marker ([`cut_marker`]): the row of a pass that
/// was cut, never an answer.
#[must_use]
pub(crate) fn is_cut(text: &str) -> bool {
    use crate::model_format::texts::{CUT_WHY, FORCE_WHY};
    let head = text.strip_prefix('[');
    [CUT_WHY, FORCE_WHY]
        .iter()
        .any(|why| head.is_some_and(|t| t.starts_with(why)))
}

/// The assistant row a CUT pass leaves — a marker on top of the context, never a half
/// answer. `why` is `"stopped by <receiver>"` (a receiver stopped the stream) or
/// `"model stopped generating"` (the pass ended with a block still open). Kept: the
/// VISIBLE text streamed so far, thinking stripped; a cut inside an open thought says so;
/// every call that did not go out is NAMED as not sent, never kept as markup.
#[must_use]
pub fn cut_marker(text_so_far: &str, why: &str) -> String {
    let (prose, unsent) = prose_and_unsent(text_so_far);
    let (visible, in_think) = visible_of(&prose);
    let why = if in_think && visible.is_empty() {
        crate::REFUSALS.render("stream.while_thinking", &[("why", why)])
    } else {
        why.to_string()
    };
    let mut lines = vec![cut_head(&why)];
    if !visible.is_empty() {
        lines.push(visible);
    }
    lines.extend(unsent);
    lines.join("\n")
}

/// The stopped pass's two halves — kept apart so a model never reads the notice
/// as its own answer. First: the VISIBLE text streamed so far (thinking stripped),
/// `None` when there is none, saved as the assistant row. Second: the notice, a
/// USER row (kind `stopped`), naming who stopped the pass, whether it was cut
/// while thinking or before any answer, and every unsent call as not sent.
#[must_use]
pub fn stop_rows(text_so_far: &str, who: &str) -> (Option<String>, String) {
    let (prose, unsent) = prose_and_unsent(text_so_far);
    let (visible, in_think) = visible_of(&prose);
    let mut head = crate::REFUSALS.render("stream.stopped_by", &[("who", &who.to_string())]);
    if in_think && visible.is_empty() {
        head.push_str(crate::REFUSALS.text("stream.thinking_suffix"));
    } else if visible.is_empty() {
        head.push_str(crate::REFUSALS.text("stream.before_answer_suffix"));
    }
    let mut lines = vec![head + "]"];
    lines.extend(unsent);
    let shown = (!visible.is_empty()).then_some(visible);
    (shown, lines.join("\n"))
}
