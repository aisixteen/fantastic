//! THE CRATE-READ TYPES (#854): a model whose native call form the `tool-parser` crate
//! (Apache-2.0, `smg-project/smg`) reads.
//!
//! One type per crate parser, named as the crate names it (every [`super::REGISTRY`]
//! entry but `default`). The crate's own model mapping picks the type ([`type_for`]); the
//! rule list ([`super::rules`]) only keeps ids off it, and an id the crate has no parser
//! for stays the `default` type (the tag grammar, [`super::default`]), which is kept as
//! it is.
//!
//! - Raw mode only: the request carries no tools and the server parses nothing. The
//!   model's raw text is what is read, as it streams.
//! - Outbound ([`Reader`]): the text outside reasoning goes to the crate's streaming
//!   parser; its calls are mapped to the internal grammar ([`super::internal::internal_text`])
//!   and come out as [`Out::Call`], the prose it
//!   leaves goes on to the `default` reader, so a call the model writes in the tag
//!   grammar is read exactly as before. Neither reasoning (`<think>` … `</think>`) nor a
//!   tag-grammar call (`<call name=…>` … `</call>`, its bytes are value bytes) is ever
//!   read for native calls, and once a native call is in flight (its arguments still
//!   streaming) neither marker is looked for: the call's bytes are its own. Native calls
//!   come out at the stream's end, after the answer's prose, a tag-grammar call as it
//!   closes, after the native calls that were whole before it, so the text a stream gives
//!   is the same however it was cut.
//! - Inbound ([`Renderer`]): the internal text is shown as it is stored; a family's
//!   chat-template call text is not written here.
//!
//! A CHOICE, not a gap: the system block of every crate type teaches the tag grammar
//! ([`super::default`]'s texts) and the history is shown in it. The request is raw text
//! with no tools array, so the model's native form is never shown to it; the crate's
//! parser reads the native call a model writes on its own, and the tag grammar it is
//! taught is read as before. Teaching a family's own call text is a later, per-family
//! step.
//!
//! The crate's streaming parsers are written for an engine's token stream, where a special
//! token (`<|tool_call_begin|>`, `[TOOL_CALLS]`) comes whole and the prose before it comes
//! in a delta of its own; a parser given a marker a char at a time, or prose and marker in
//! one delta, loses text or the call. So the text is cut before it goes to the parser the
//! way a tokenizer cuts it ([`tag_end`]): every `<…>` and `[…]` is one piece, the text
//! between two is cut in pieces of its own ([`Read::run`]), by where it stands in the text
//! and not by the deltas the answer arrived in: what the parser is given, and so what it
//! makes of it, is the same for one delta or a thousand.
//!
//! The crate's parsers are `async_trait` methods that never wait on anything: each is
//! driven to its end in one poll ([`FutureExt::now_or_never`]); one that did not end is a
//! [`Out::Bad`].

use std::collections::BTreeMap;
use std::sync::OnceLock;

use futures_util::FutureExt;
use openai_protocol::common::{Function, Tool};
use serde_json::{Map, Value};
use tool_parser::types::ToolCallItem;
use tool_parser::{ParserFactory, ToolParser};

use super::internal::{internal_text, send_args, text_of, REPORT_OTHER};
use super::{default, fill, Out, Outbound, Reader, Renderer};
use crate::think::{THINK_CLOSE, THINK_OPEN};
use crate::tool_parse::grammar::{envelopes, CLOSE, OPEN};
use crate::tool_parse::TOOLS;

/// A tool name that is not one of ours: `{name}`, `{tools}`.
pub(crate) const REPORT_NOT_A_TOOL: &str = include_str!("res/native/report_not_a_tool.txt");
/// The arguments are not one JSON object: `{error}`.
pub(crate) const REPORT_ARGS: &str = include_str!("res/native/report_args.txt");
/// The arguments are JSON, but not an object.
pub(crate) const REPORT_ARGS_SHAPE: &str = include_str!("res/native/report_args_shape.txt");
/// A `stop` with no non-empty `reason` (S25).
pub(crate) const REPORT_STOP_REASON: &str = include_str!("res/native/report_stop_reason.txt");

/// The type the crate's own model mapping gives `model_id` ([`ParserFactory`]'s
/// `resolve_model_to_parser`): the type named as the crate's parser, [`super::DEFAULT`]
/// when the crate maps the id to no parser, or to one that reads no model's own call form
/// (`json`, `passthrough`: no type of that name).
pub(crate) fn type_for(model_id: &str) -> &'static str {
    factory()
        .registry()
        .resolve_model_to_parser(model_id)
        .and_then(|parser| super::declared(&parser))
        .map_or(super::DEFAULT, |d| d.name)
}

/// The crate's factory, built once.
fn factory() -> &'static ParserFactory {
    static F: OnceLock<ParserFactory> = OnceLock::new();
    F.get_or_init(ParserFactory::new)
}

/// One type of [`FAMILIES`]: both halves, one value.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Native {
    /// The crate's parser name, and the type's.
    pub(crate) parser: &'static str,
}

impl Renderer for Native {
    fn name(&self) -> &'static str {
        self.parser
    }

    fn rev(&self) -> u32 {
        1
    }

    fn render(&self, text: &str) -> String {
        text.to_string()
    }
}

impl Reader for Native {
    fn outbound(&self) -> Box<dyn Outbound> {
        Box::new(Read::new(self.parser))
    }
}

/// The `qwen` type, as the tests that need a second type use it.
#[cfg(test)]
pub(crate) const QWEN: Native = Native { parser: "qwen" };
/// A `done` call, as a `qwen` model writes it.
#[cfg(test)]
pub(crate) const DONE_CALL: &str =
    "<tool_call>\n{\"name\": \"done\", \"arguments\": {}}\n</tool_call>";
/// A `qwen` call the reader refuses: a key beside `routing` and `payload`.
#[cfg(test)]
pub(crate) const BAD_CALL: &str = "<tool_call>\n{\"name\": \"send\", \"arguments\": {\"routing\": {\"target_id\": \"notes\"}, \"payload\": {\"type\": \"read\"}, \"extra\": 1}}\n</tool_call>";

/// A call as the crate streams it: its name once, its arguments in pieces.
#[derive(Debug, Default)]
struct Pending {
    /// The tool name, when the crate gave it.
    name: Option<String>,
    /// The arguments' JSON so far.
    args: String,
}

/// What reading a [`Pending`] call came to.
enum Made {
    /// The internal call text.
    Call(String),
    /// A call that was cut: the name, when it was whole.
    Cut(Option<String>),
    /// A call that cannot run, with the report.
    Bad(String),
}

/// Where the answer is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    /// Text the crate's parser reads.
    Free,
    /// Between `<think>` and `</think>`.
    Think,
    /// Inside a tag-grammar call.
    Call,
}

/// The streaming state of one answer.
struct Read {
    /// The crate's parser for the type.
    parser: Box<dyn ToolParser>,
    /// Our tools, as the crate's parsers name them.
    tools: Vec<Tool>,
    /// The `default` reader the prose and the reasoning go on to.
    text: Box<dyn Outbound>,
    /// The calls, by the crate's index.
    calls: BTreeMap<usize, Pending>,
    /// Where the answer is: free text, reasoning, or a tag-grammar call.
    mode: Mode,
    /// The end of a delta that may be the start of a reasoning marker or a tag-grammar
    /// call.
    held: String,
    /// The tag-grammar call so far, from its opener, while [`Mode::Call`].
    env: String,
    /// How much of [`Self::env`] went on to the prose already.
    sent: usize,
    /// The end of the text the parser was given, held while it may be the start of a
    /// special token ([`tag_end`]).
    ptail: String,
    /// The text of the current run (between two special tokens) not yet given to the
    /// parser, and how many chars of the run were.
    runbuf: String,
    run_len: usize,
    /// Every byte given to the parser, and how far the text it gave back reaches into it
    /// ([`Self::align`]).
    raw: String,
    at: usize,
    /// How many native calls came out already.
    emitted: usize,
    /// The answer ended in the start of a native call that named nothing yet.
    cut_start: bool,
    /// A `Bad` was given: nothing more is forwarded or read.
    failed: bool,
}

impl Read {
    fn new(parser: &str) -> Self {
        let parser = factory()
            .registry()
            .create_parser(parser)
            .unwrap_or_else(|| panic!("the crate has no parser `{parser}`"));
        let tools = TOOLS
            .iter()
            .map(|name| Tool {
                tool_type: "function".to_string(),
                function: Function {
                    name: (*name).to_string(),
                    description: None,
                    parameters: None,
                    strict: None,
                    extra: Map::new(),
                },
            })
            .collect();
        Self {
            parser,
            tools,
            text: default::Tags.outbound(),
            calls: BTreeMap::new(),
            mode: Mode::Free,
            held: String::new(),
            env: String::new(),
            sent: 0,
            ptail: String::new(),
            runbuf: String::new(),
            run_len: 0,
            raw: String::new(),
            at: 0,
            emitted: 0,
            cut_start: false,
            failed: false,
        }
    }

    /// Prose or reasoning, on to the `default` reader.
    fn put_text(&mut self, text: &str, outs: &mut Vec<Out>) {
        if text.is_empty() {
            return;
        }
        let got = self.text.feed(text);
        if got.iter().any(|o| matches!(o, Out::Bad { .. })) {
            self.failed = true;
        }
        if got.iter().any(|o| matches!(o, Out::Call { .. })) {
            self.flush(outs);
        }
        outs.extend(got);
    }

    /// The native calls that are whole come out, in the crate's order, before a tag-grammar
    /// call that closes after them. One that is cut or cannot run stays for [`finish`].
    fn flush(&mut self, outs: &mut Vec<Out>) {
        while let Some((&index, call)) = self.calls.first_key_value() {
            let Made::Call(text) = Self::make(call) else {
                return;
            };
            outs.push(Out::Call { text });
            self.calls.remove(&index);
            self.emitted += 1;
        }
    }

    /// How many calls of the text given to the parser are whole, by the crate's own whole-
    /// text parse. A streaming parser completes the JSON of a call that was cut (a token
    /// limit, a dropped link) and gives it as a call; the whole-text parse reads a call only
    /// at its end, so it says which of the streamed calls ended and which were cut. An error
    /// or a parse that does not end counts every call whole.
    fn whole_calls(&self) -> usize {
        match self.parser.parse_complete(&self.raw).now_or_never() {
            Some(Ok((_, calls))) => calls.len(),
            _ => usize::MAX,
        }
    }

    /// A native call is in flight: it has begun and its arguments are not yet one whole
    /// JSON value.
    fn in_call(&self) -> bool {
        self.calls.last_key_value().is_some_and(|(_, c)| {
            c.name.is_some()
                && serde_json::from_str::<Value>(&c.args).is_err_and(|e| e.is_eof())
        })
    }

    /// The crate's items into [`Self::calls`].
    fn absorb(&mut self, items: Vec<ToolCallItem>) {
        for item in items {
            let call = self.calls.entry(item.tool_index).or_default();
            if let Some(name) = item.name {
                call.name = Some(name);
            }
            call.args.push_str(&item.parameters);
        }
    }

    /// Text outside reasoning and tag-grammar calls, to the crate's parser, cut as a
    /// tokenizer cuts it ([`tag_end`]).
    fn put_parser(&mut self, text: &str, outs: &mut Vec<Out>) {
        let mut buf = std::mem::take(&mut self.ptail);
        buf.push_str(text);
        let (mut at, mut plain) = (0, 0);
        while let Some(rel) = buf[at..].find(['<', '[']) {
            if self.failed {
                return;
            }
            let start = at + rel;
            match tag_end(&buf[start..]) {
                Tag::Whole(n) => {
                    self.run(&buf[plain..start], true, outs);
                    self.parse(&buf[start..start + n], outs);
                    at = start + n;
                    plain = at;
                }
                Tag::Plain => at = start + 1,
                Tag::More => {
                    self.run(&buf[plain..start], false, outs);
                    self.ptail = buf[start..].to_string();
                    return;
                }
            }
        }
        self.run(&buf[plain..], false, outs);
    }

    /// `text` is more of the current run between two special tokens; `ended` says a token
    /// or the answer's end follows it. The run goes to the parser cut as a tokenizer cuts
    /// prose ([`Cut::Word`]) for its first [`RUN_FINE`] chars, then in blocks of
    /// [`RUN_COARSE`] (a long argument would cost a parse per piece), the last piece when
    /// the run ends. Where the cuts fall depends on the run alone.
    fn run(&mut self, text: &str, ended: bool, outs: &mut Vec<Out>) {
        self.runbuf.push_str(text);
        while !self.failed {
            let cut = if self.run_len < RUN_FINE {
                Cut::Word
            } else {
                Cut::Block
            };
            let Some(end) = cut.piece_end(&self.runbuf) else {
                break;
            };
            let piece: String = self.runbuf.drain(..end).collect();
            self.run_len += piece.chars().count();
            self.parse(&piece, outs);
        }
        if ended && !self.failed {
            let rest = std::mem::take(&mut self.runbuf);
            self.parse(&rest, outs);
            self.run_len = 0;
        }
    }

    /// What the parser holds of the text so far goes on to the prose: the held end of the
    /// text, and the whitespace a parser keeps back before a marker that did not come. Only
    /// where no native call has begun.
    fn settle(&mut self, ending: bool, outs: &mut Vec<Out>) {
        let held = std::mem::take(&mut self.ptail);
        self.run(&held, true, outs);
        if !self.failed && self.calls.is_empty() {
            let rest = self.parser.take_unstreamed_normal_text();
            // at the answer's end, text the parser held back that follows what it took for
            // a call's start, or is that start, is part of a call that was cut, not prose
            let cut = ending
                && !rest.is_empty()
                && (self.parser.has_tool_markers(&rest) || self.dropped_before(&rest));
            if cut {
                self.cut_start = true;
            } else {
                self.align(&rest, outs);
            }
            if ending && !self.cut_start && !self.raw[self.at..].trim().is_empty() {
                self.cut_start = self.whole_calls() == 0;
            }
        }
        self.align_end(outs);
    }

    /// Non-whitespace text of the parser's input lies between what its prose reached and
    /// `prose`: the parser took it for something other than prose.
    fn dropped_before(&self, prose: &str) -> bool {
        let tail = &self.raw[self.at..];
        !tail.starts_with(prose)
            && locate(tail, prose).is_some_and(|(gap, _)| !tail[..gap].trim().is_empty())
    }

    /// The prose a parser gave back, with the bytes it trimmed put back. A parser's prose
    /// is the text it was given less its calls, and less the whitespace it keeps back or
    /// trims around a call or at the ends; that is not ours to lose: the text outside a
    /// call comes out as the model wrote it. Each piece is found in the text given to the
    /// parser, from where the last one ended; what lies between is the whitespace the
    /// parser dropped, or a call, whose own bytes go and whose whitespace around it stays.
    /// A piece that is not found is given as it is.
    fn align(&mut self, prose: &str, outs: &mut Vec<Out>) {
        let mut rest = prose;
        let mut out = String::new();
        while !rest.is_empty() {
            let tail = &self.raw[self.at..];
            let same = common_prefix(tail, rest);
            if same > 0 {
                out.push_str(&rest[..same]);
                self.at += same;
                rest = &rest[same..];
                continue;
            }
            let Some((gap, found)) = locate(tail, rest) else {
                out.push_str(rest);
                break;
            };
            out.push_str(&kept(&tail[..gap]));
            out.push_str(&rest[..found]);
            self.at += gap + found;
            rest = &rest[found..];
        }
        self.put_text(&out, outs);
    }

    /// The end of the text given to the parser that no prose of its reached: the
    /// whitespace the parser kept back, and the whitespace around a call. Where the text
    /// leaves the parser's hands (a reasoning marker, a tag-grammar call, the answer's end).
    fn align_end(&mut self, outs: &mut Vec<Out>) {
        let tail = self.raw[self.at..].to_string();
        self.at = self.raw.len();
        self.put_text(&kept(&tail), outs);
    }

    fn parse(&mut self, text: &str, outs: &mut Vec<Out>) {
        if text.is_empty() || self.failed {
            return;
        }
        self.raw.push_str(text);
        match self
            .parser
            .parse_incremental(text, &self.tools)
            .now_or_never()
        {
            Some(Ok(result)) => {
                self.absorb(result.calls);
                self.align(&result.normal_text, outs);
            }
            Some(Err(e)) => self.bad(fill(REPORT_OTHER, &[("error", &e.to_string())]), outs),
            None => self.bad(
                fill(REPORT_OTHER, &[("error", "the parser did not finish")]),
                outs,
            ),
        }
    }

    fn bad(&mut self, report: String, outs: &mut Vec<Out>) {
        self.failed = true;
        outs.push(Out::Bad { report });
    }

    /// One delta in: split at the reasoning markers and the tag-grammar calls, the end of
    /// a delta that may be the start of either held for the next.
    fn take(&mut self, delta: &str, outs: &mut Vec<Out>) {
        let mut buf = std::mem::take(&mut self.held);
        buf.push_str(delta);
        while !buf.is_empty() && !self.failed {
            match self.mode {
                Mode::Think => match buf.find(THINK_CLOSE) {
                    Some(i) => {
                        let end = i + THINK_CLOSE.len();
                        self.put_text(&buf[..end], outs);
                        buf = buf[end..].to_string();
                        self.mode = Mode::Free;
                    }
                    None => {
                        let keep = partial(&buf, &[THINK_CLOSE]);
                        let (now, later) = buf.split_at(buf.len() - keep);
                        self.put_text(now, outs);
                        self.held = later.to_string();
                        return;
                    }
                },
                Mode::Free => {
                    let think = buf.find(THINK_OPEN);
                    let call = envelopes(&buf).first().map(|e| e.0);
                    let at = match (think, call) {
                        (Some(t), Some(c)) => Some(t.min(c)),
                        (t, c) => t.or(c),
                    };
                    if let Some(at) = at {
                        // a native call in flight owns its bytes: a marker inside its
                        // arguments is not read as one
                        self.put_parser(&buf[..at], outs);
                        if self.in_call() {
                            let rest = std::mem::take(&mut buf);
                            self.put_parser(&rest[at..], outs);
                            continue;
                        }
                        self.settle(false, outs);
                        if think == Some(at) {
                            let end = at + THINK_OPEN.len();
                            self.put_text(&buf[at..end], outs);
                            buf = buf[end..].to_string();
                            self.mode = Mode::Think;
                        } else {
                            // the native calls before it come out first
                            self.flush(outs);
                            buf = buf[at..].to_string();
                            self.env.clear();
                            self.sent = 0;
                            self.mode = Mode::Call;
                        }
                    } else if self.in_call() {
                        let rest = std::mem::take(&mut buf);
                        self.put_parser(&rest, outs);
                    } else {
                        let keep = if could_open_call(&buf) {
                            buf.len() - buf.rfind('<').unwrap_or(buf.len())
                        } else {
                            partial(&buf, &[THINK_OPEN])
                        };
                        let (now, later) = buf.split_at(buf.len() - keep);
                        self.put_parser(now, outs);
                        self.held = later.to_string();
                        return;
                    }
                }
                Mode::Call => {
                    let mut from = self.env.len().saturating_sub(CLOSE.len() - 1);
                    while !self.env.is_char_boundary(from) {
                        from -= 1;
                    }
                    self.env.push_str(&buf);
                    buf.clear();
                    // the closer is looked for only where this delta wrote one
                    let closed = self.env[from..].contains(CLOSE).then(|| {
                        envelopes(&self.env)
                            .first()
                            .and_then(|e| e.2)
                            .map(|e| e + CLOSE.len())
                    });
                    match closed.flatten() {
                        Some(stop) => {
                            let call = std::mem::take(&mut self.env);
                            let (whole, rest) = call.split_at(stop);
                            self.put_text(&whole[self.sent..], outs);
                            buf = rest.to_string();
                            self.mode = Mode::Free;
                        }
                        None => {
                            let new = self.env[self.sent..].to_string();
                            self.put_text(&new, outs);
                            self.sent = self.env.len();
                        }
                    }
                }
            }
        }
    }

    /// The call as the internal grammar, or why it is not one.
    fn make(call: &Pending) -> Made {
        let Some(name) = call.name.clone() else {
            return Made::Cut(None);
        };
        let value: Value = match serde_json::from_str(&call.args) {
            Ok(v) => v,
            Err(e) if e.is_eof() => return Made::Cut(Some(name)),
            Err(e) => {
                return Made::Bad(fill(REPORT_ARGS, &[("error", &e.to_string())]));
            }
        };
        let Value::Object(args) = value else {
            return Made::Bad(REPORT_ARGS_SHAPE.to_string());
        };
        if !TOOLS.contains(&name.as_str()) {
            return Made::Bad(fill(
                REPORT_NOT_A_TOOL,
                &[("name", &name), ("tools", &TOOLS.join(", "))],
            ));
        }
        let internal = if name == "send" {
            match send_args(&args) {
                Ok(a) => a,
                Err(report) => return Made::Bad(report),
            }
        } else {
            let reason = args.get("reason").map(text_of);
            let has_reason = reason
                .as_ref()
                .and_then(Value::as_str)
                .is_some_and(|s| !s.trim().is_empty());
            if name == "stop" && !has_reason {
                return Made::Bad(REPORT_STOP_REASON.to_string());
            }
            args.iter().map(|(k, v)| (k.clone(), text_of(v))).collect()
        };
        match internal_text(&name, &internal) {
            Ok(text) => Made::Call(text),
            Err(report) => Made::Bad(report),
        }
    }
}

impl Outbound for Read {
    fn feed(&mut self, delta: &str) -> Vec<Out> {
        let mut outs = Vec::new();
        if !self.failed {
            self.take(delta, &mut outs);
        }
        outs
    }

    fn finish(&mut self) -> Vec<Out> {
        let mut outs = Vec::new();
        if self.failed {
            return outs;
        }
        let held = std::mem::take(&mut self.held);
        match self.mode {
            Mode::Free => self.put_parser(&held, &mut outs),
            Mode::Think | Mode::Call => self.put_text(&held, &mut outs),
        }
        self.settle(true, &mut outs);
        if let Some(items) = self.parser.get_unstreamed_tool_args() {
            self.absorb(items);
        }
        if !self.calls.is_empty() {
            let rest = self.parser.take_unstreamed_normal_text();
            self.align(&rest, &mut outs);
        }
        self.align_end(&mut outs);
        if self.failed {
            return outs;
        }
        let mut open = self.cut_start.then_some(Out::Open {
            name: None,
            target: None,
        });
        let whole = self.whole_calls();
        for (i, call) in std::mem::take(&mut self.calls).values().enumerate() {
            // a call that did not end is cut, whatever its completed arguments make of it
            let made = if self.emitted + i >= whole {
                Made::Cut(call.name.clone())
            } else {
                Self::make(call)
            };
            match made {
                Made::Call(text) => outs.push(Out::Call { text }),
                Made::Cut(name) => {
                    let target = name.as_ref().and_then(|_| cut_target(&call.args));
                    open = Some(Out::Open { name, target });
                    break;
                }
                Made::Bad(report) => {
                    self.bad(report, &mut outs);
                    return outs;
                }
            }
        }
        let tail = self.text.finish();
        let text_open = tail.iter().any(|o| matches!(o, Out::Open { .. }));
        outs.extend(tail);
        if let (Some(open), false) = (open, text_open) {
            // the head of the cut call as the internal grammar writes it, for the marker
            // that names the call as not sent
            if let Out::Open {
                name: Some(name),
                target,
            } = &open
            {
                let mut head = format!("{OPEN} name=\"{name}\">");
                if let Some(target) = target {
                    head.push_str(&format!("<routing><target_id>{target}</target_id>"));
                }
                outs.push(Out::Text(head));
            }
            outs.push(open);
        }
        outs
    }
}

/// The `target_id` of a cut send's arguments, when its string was written whole.
fn cut_target(args: &str) -> Option<String> {
    let rest = &args[args.find("\"routing\"")?..];
    let rest = &rest[rest.find("\"target_id\"")? + "\"target_id\"".len()..];
    let value = rest.trim_start().strip_prefix(':')?.trim_start();
    serde_json::Deserializer::from_str(value)
        .into_iter::<String>()
        .next()?
        .ok()
}

/// The byte length of the longest common start of `a` and `b`, on a char boundary.
fn common_prefix(a: &str, b: &str) -> usize {
    a.char_indices()
        .zip(b.chars())
        .find(|((_, x), y)| x != y)
        .map_or(a.len().min(b.len()), |((i, _), _)| i)
}

/// Where the start of `prose` is in `tail`: the byte length of what lies before it and of
/// the start found (the most of `prose`'s first [`NEEDLE`] chars that `tail` holds, down
/// to one char), the whitespace-only gap first.
fn locate(tail: &str, prose: &str) -> Option<(usize, usize)> {
    let lead = tail.len() - tail.trim_start().len();
    let ends: Vec<usize> = prose
        .char_indices()
        .map(|(i, c)| i + c.len_utf8())
        .take(NEEDLE)
        .collect();
    for end in ends.iter().rev() {
        let needle = &prose[..*end];
        if tail[lead..].starts_with(needle) {
            return Some((lead, *end));
        }
    }
    for end in ends.iter().rev() {
        let needle = &prose[..*end];
        if let Some(at) = tail.find(needle) {
            return Some((at, *end));
        }
    }
    None
}

/// What of a gap the parser's prose leaves out stays: all of it when it is whitespace, the
/// whitespace at its two ends when it holds a call.
fn kept(gap: &str) -> String {
    if gap.trim().is_empty() {
        return gap.to_string();
    }
    let lead = &gap[..gap.len() - gap.trim_start().len()];
    let trail = &gap[gap.trim_end().len()..];
    format!("{lead}{trail}")
}

/// How many chars of a piece of prose are looked for in the text given to the parser.
const NEEDLE: usize = 32;

/// The length of the longest end of `buf` that is the start of one of `markers`, short of
/// the whole marker.
fn partial(buf: &str, markers: &[&str]) -> usize {
    markers
        .iter()
        .flat_map(|m| (1..m.len()).rev().find(|k| buf.ends_with(&m[..*k])))
        .max()
        .unwrap_or(0)
}

/// `buf` ends where a tag-grammar call opener or a reasoning marker may be starting:
/// from its last `<`, `<call`, a space and the start of `name`, or the start of
/// `<think>`.
fn could_open_call(buf: &str) -> bool {
    let Some(at) = buf.rfind('<') else {
        return false;
    };
    let tail = &buf[at..];
    if OPEN.starts_with(tail) || THINK_OPEN.starts_with(tail) {
        return true;
    }
    let Some(rest) = tail.strip_prefix(OPEN) else {
        return false;
    };
    let named = rest.trim_start_matches(char::is_whitespace);
    rest.is_empty() || (rest.starts_with(char::is_whitespace) && "name".starts_with(named))
}

/// What a `<` or a `[` at the start of `text` begins.
#[derive(Debug, PartialEq, Eq)]
enum Tag {
    /// A special token, this many bytes: `<…>` or `[…]` on one line.
    Whole(usize),
    /// Not a token: part of the text around it.
    Plain,
    /// The text ends before it is known.
    More,
}

/// The chars of a run between two special tokens the parser is given one at a time.
const RUN_FINE: usize = 4096;
/// The block the rest of a longer run is given in.
const RUN_COARSE: usize = 256;
/// The longest a `<…>` special token is taken to be, in bytes.
const ANGLE_MAX: usize = 96;
/// The longest a `[…]` special token is taken to be, in bytes.
const SQUARE_MAX: usize = 40;

/// Whether `text`, which starts with `<` or `[`, starts a special token as a tokenizer
/// would hand it on: up to the matching `>` or `]` on one line, with no other opener of its
/// own kind inside and within a length.
fn tag_end(text: &str) -> Tag {
    let mut chars = text.char_indices();
    let Some((_, open)) = chars.next() else {
        return Tag::Plain;
    };
    let (close, max) = if open == '<' {
        ('>', ANGLE_MAX)
    } else {
        (']', SQUARE_MAX)
    };
    for (i, c) in chars {
        if c == close {
            return Tag::Whole(i + c.len_utf8());
        }
        if c == '\n' || c == open || i >= max {
            return Tag::Plain;
        }
    }
    Tag::More
}

/// How the text between two special tokens is cut for a parser.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cut {
    /// A word at a time, a leading space with it, as a tokenizer cuts prose.
    Word,
    /// Blocks of [`RUN_COARSE`] chars.
    Block,
}

impl Cut {
    /// Where the first piece of `run` ends, `None` while more text is needed to say.
    fn piece_end(self, run: &str) -> Option<usize> {
        match self {
            Self::Block => run.char_indices().nth(RUN_COARSE).map(|(i, _)| i),
            Self::Word => word_end(run),
        }
    }
}

/// A char's class for [`word_end`].
fn class(c: char) -> u8 {
    if c.is_whitespace() {
        0
    } else if c.is_alphabetic() || c == '_' {
        1
    } else if c.is_numeric() {
        2
    } else {
        3
    }
}

/// The end of the first word of `run`, with the one space before it: a run of letters, of
/// digits, or of other chars; a run of whitespace is a piece of its own. `None` while the
/// run ends inside it.
fn word_end(run: &str) -> Option<usize> {
    let mut chars = run.char_indices().peekable();
    let (_, first) = chars.next()?;
    let mut kind = class(first);
    if first == ' ' {
        match chars.peek() {
            Some(&(_, next)) if class(next) != 0 => {
                kind = class(next);
                chars.next();
            }
            Some(_) => {}
            None => return None,
        }
    }
    for (i, c) in chars {
        if class(c) != kind {
            return Some(i);
        }
    }
    None
}

/// The internal call text of a call the crate gave as `name` and `args`, or the report
/// that refuses it; an empty `Err` is a call that was cut.
#[cfg(test)]
pub(super) fn make_call(name: &str, args: &str) -> Result<String, String> {
    match Read::make(&Pending {
        name: Some(name.to_string()),
        args: args.to_string(),
    }) {
        Made::Call(text) => Ok(text),
        Made::Cut(_) => Err(String::new()),
        Made::Bad(report) => Err(report),
    }
}
