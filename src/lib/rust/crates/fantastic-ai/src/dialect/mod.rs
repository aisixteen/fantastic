//! THE DIALECT LAYER: our calls ↔ the text a model writes.
//!
//! A call is PURE JSON: `{"name": …, "arguments": {"routing": …, "payload": …}}` ([`Call`]).
//! [`for_model`] picks the model's [`Dialect`] — two functions, `render` (calls → the model's
//! own call text) and `parse` (model text → calls) — declared once in [`DIALECTS`], first
//! match wins:
//! - CRATE: the `tool-parser` crate parses; the model's OWN chat template (bundled under
//!   `templates/`, rendered with minijinja) renders. `routing`/`payload` travel as JSON
//!   strings, so a format that writes nested values untyped (Gemma) keeps their types; a
//!   JSON-bodied format (the `qwen` parser: granite, qwen3, qwen25) gets them as objects.
//! - CUSTOM: a hand-written pair ([`Source::Custom`]): `xml`, our own form's exact twin in
//!   XML (`<invoke name="send"><parameter name="routing">{…}</parameter>…</invoke>`, #944).
//! - DEFAULT: our own pure-JSON form, `{json}`, for every model not declared
//!   (hosted Claude, Gemini, GPT included: they are taught it).
//!
//! OUR OWN FORMS (#944): a model with no native dialect is written in one of ours, `json`
//! or `xml`, as its CHAT's record's `call_form` names ([`CALL_FORM`], #1149); absent: `json`.

use std::sync::{Arc, OnceLock};

use futures_util::FutureExt;
use minijinja::{context, Environment, Error, ErrorKind};
use serde_json::{json, Map, Value};
use tool_parser::ParserFactory;

use crate::grammar::Grammar;

mod native;
use native::{hermes_open, per_call_marker, thought_tags};
pub(crate) use native::{native_blocks, wrapper_openers};

/// One call, pure JSON, AS WRITTEN: its names are the grammar's ([`Grammar`]).
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    /// The tool's name as written (the grammar's `tools`).
    pub name: String,
    /// Its arguments: a `send`'s carry the grammar's `routing` and `payload` keys.
    pub arguments: Value,
}

type RenderFn = dyn Fn(&[Call]) -> Result<String, String> + Send + Sync;
type ParseFn = dyn Fn(&str) -> Result<(String, Vec<Call>), String> + Send + Sync;
type StartsFn = dyn Fn(&str) -> Vec<usize> + Send + Sync;
type MarkerFn = dyn Fn(&str) -> bool + Send + Sync;

/// A model's call dialect: render our calls in its text, parse its text into our calls.
pub struct Dialect {
    /// The declared id (`json` for the default).
    pub id: &'static str,
    /// Our calls → the model's own call text.
    pub render: Box<RenderFn>,
    /// The model's text → (its prose, our calls).
    pub parse: Box<ParseFn>,
    /// Whether a text holds a tool marker of this dialect (a call, whole or cut).
    pub marker: Box<MarkerFn>,
    /// The byte index where each call block of a text starts (a call, whole or cut).
    pub starts: Box<StartsFn>,
    /// The call grammar it reads and writes.
    pub grammar: &'static Grammar,
}

/// Where a declared model's two functions come from.
enum Source {
    /// Our own pure-JSON form (`{json}`), for the ids that must stay on it.
    Default,
    /// The crate's parser `parser`, the bundled chat template `template`.
    /// `per_call` names (in `res/dialect.json`) the literal that opens EACH call of a format
    /// whose marker opens a whole section of them (empty: the marker opens one call).
    Crate {
        parser: &'static str,
        template: &'static str,
        per_call: &'static str,
    },
    /// A hand-written pair.
    Custom(fn(&'static Grammar) -> Dialect),
}

/// THE DECLARATIONS: (id, model-id fragments matched case-insensitively, source). Order
/// matters: the first entry with a matching fragment wins. Only the families whose chat
/// template is bundled and tested are mapped: any other id (a newer version of a family
/// included) is our own form.
const DIALECTS: &[(&str, &[&str], Source)] = &[
    // the ids a family's fragment would take that read no call form of that family
    (
        "json",
        &[
            // later versions of a family write another form than the bundled template's
            "deepseek-v3.2",
            "kimi-k2.",
            "minimax-m2.",
        ],
        Source::Default,
    ),
    // our own form in XML: chosen by a chat's `call_form`, never by a model id
    ("xml", &[], Source::Custom(xml_dialect)),
    (
        "qwen38",
        &["qwen3.8"],
        crate_src("qwen_xml", include_str!("templates/qwen38.jinja")),
    ),
    (
        "qwen35",
        &["qwen3.5"],
        crate_src("qwen_xml", include_str!("templates/qwen35.jinja")),
    ),
    (
        "qwen3coder",
        &["qwen3-coder"],
        crate_src("qwen_xml", include_str!("templates/qwen3coder.jinja")),
    ),
    (
        "qwen3",
        &["qwen3-", "qwen3:"],
        crate_src("qwen", include_str!("templates/qwen3.jinja")),
    ),
    (
        "qwen25",
        &["qwen2.5"],
        crate_src("qwen", include_str!("templates/qwen25.jinja")),
    ),
    (
        "deepseek_v31",
        &["deepseek-v3.1"],
        crate_calls(
            "deepseek31",
            include_str!("templates/deepseek_v31.jinja"),
            "deepseek",
        ),
    ),
    (
        "deepseek_v3",
        &["deepseek-v3"],
        crate_calls(
            "deepseek",
            include_str!("templates/deepseek_v3.jinja"),
            "deepseek",
        ),
    ),
    (
        "glm47",
        &["glm-4.7"],
        crate_src("glm47_moe", include_str!("templates/glm47.jinja")),
    ),
    (
        "glm46",
        &["glm-4.6"],
        crate_src("glm45_moe", include_str!("templates/glm46.jinja")),
    ),
    (
        "glm45",
        &["glm-4.5"],
        crate_src("glm45_moe", include_str!("templates/glm45.jinja")),
    ),
    (
        "kimi_k2",
        &["kimi-k2"],
        crate_calls("kimik2", include_str!("templates/kimi_k2.jinja"), "kimi_k2"),
    ),
    (
        "minimax_m3",
        &["minimax-m3"],
        crate_src("minimax_m3", include_str!("templates/minimax_m3.jinja")),
    ),
    (
        "minimax_m2",
        &["minimax-m2"],
        crate_src("minimax_m2", include_str!("templates/minimax_m2.jinja")),
    ),
    (
        "gemma4",
        &["gemma-4", "gemma4"],
        crate_src("gemma4", include_str!("templates/gemma4.jinja")),
    ),
    (
        "inkling",
        &["inkling"],
        crate_src("inkling", include_str!("templates/inkling.jinja")),
    ),
    (
        "granite",
        &["granite-3", "granite-4"],
        crate_src("qwen", include_str!("templates/granite.jinja")),
    ),
];

const fn crate_src(parser: &'static str, template: &'static str) -> Source {
    Source::Crate {
        parser,
        template,
        per_call: "",
    }
}

const fn crate_calls(
    parser: &'static str,
    template: &'static str,
    per_call: &'static str,
) -> Source {
    Source::Crate {
        parser,
        template,
        per_call,
    }
}

type Built = Vec<(&'static str, &'static [&'static str], Arc<Dialect>)>;

/// Every declared dialect in [`Grammar::offering`]`(line_summary)`, built once per set:
/// a chat whose record leaves `line_summary` off reads its answers in the second (#709).
fn built_in(line_summary: bool) -> &'static Built {
    static ALL: OnceLock<Built> = OnceLock::new();
    static NO_LINE: OnceLock<Built> = OnceLock::new();
    let cell = if line_summary { &ALL } else { &NO_LINE };
    cell.get_or_init(|| {
        DIALECTS
            .iter()
            .map(|(id, frags, src)| {
                let g = Grammar::offering(line_summary);
                let d = match src {
                    Source::Default => default_dialect(g),
                    Source::Crate {
                        parser,
                        template,
                        per_call,
                    } => crate_dialect(id, parser, template, per_call_marker(per_call), g),
                    Source::Custom(make) => make(g),
                };
                (*id, *frags, Arc::new(d))
            })
            .collect()
    })
}

/// The dialect for `model`: the first declared id with a matching fragment, else the one
/// of our own forms `call_form` names (the chat record's [`CALL_FORM`]): [`XML_ID`],
/// or [`DEFAULT_ID`] for anything else and when absent.
pub fn for_model(model: &str, call_form: Option<&str>) -> &'static Dialect {
    let m = model.to_ascii_lowercase();
    built_in(true)
        .iter()
        .find(|(_, frags, _)| frags.iter().any(|f| m.contains(f)))
        .map_or_else(
            || {
                by_id(if call_form == Some(XML_ID) {
                    XML_ID
                } else {
                    DEFAULT_ID
                })
            },
            |(_, _, d)| &**d,
        )
}

/// The id of our own form: the dialect of every model not declared.
pub const DEFAULT_ID: &str = "json";

/// The id of our own form's XML twin.
pub const XML_ID: &str = "xml";

/// The provider record field that picks which of our own forms a model with no native
/// dialect is written in: `json` (the default) or `xml`.
pub const CALL_FORM: &str = "call_form";

/// The dialect declared as `id`. A pass keeps its dialect's id; this reads it back.
///
/// # Panics
/// `id` is not declared: ids come from [`ids`] or [`Dialect::id`].
pub fn by_id(id: &str) -> &'static Dialect {
    offering(id, true)
}

/// The dialect declared as `id`, reading and writing in [`Grammar::offering`]`(line_summary)`:
/// the one a chat reads its model's answers with, as its record offers the call (#709).
///
/// # Panics
/// `id` is not declared.
pub fn offering(id: &str, line_summary: bool) -> &'static Dialect {
    built_in(line_summary)
        .iter()
        .find(|(i, _, _)| *i == id)
        .map(|(_, _, d)| &**d)
        .unwrap_or_else(|| panic!("dialect `{id}` is not declared"))
}

/// Every declared id, in declaration order.
pub fn ids() -> Vec<&'static str> {
    DIALECTS.iter().map(|(id, _, _)| *id).collect()
}

/// A hash of everything the layer writes with: the shipped call grammar, ids, fragments,
/// parser names and the bytes of every bundled template. The render cache's epoch holds it, so editing a template
/// drops what was cached under the old one.
pub fn fingerprint() -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    let mut part = |b: &[u8]| {
        h.update((b.len() as u64).to_le_bytes());
        h.update(b);
    };
    part(crate::grammar::SHIPPED.as_bytes());
    for (id, frags, src) in DIALECTS {
        part(id.as_bytes());
        for f in *frags {
            part(f.as_bytes());
        }
        match src {
            Source::Default => part(b"default"),
            Source::Crate {
                parser, template, ..
            } => {
                part(parser.as_bytes());
                part(template.as_bytes());
            }
            Source::Custom(_) => part(b"custom"),
        }
    }
    h.finalize().into()
}

impl Dialect {
    /// `text` (prose and OUR calls, as stored) written for this model: every call of ours
    /// is the model's own call text, the prose byte for byte. A run of calls with only
    /// white space between them is rendered as one turn. Pure: the same text gives the
    /// same bytes. Identity for our own form. A call set the template refuses is a fault
    /// (no fallback to our form, owner 2026-12-03): every shipped dialect is tested to render
    /// every call shape.
    pub fn render_text(&self, text: &str) -> Result<String, String> {
        if self.id == DEFAULT_ID {
            return Ok(text.to_string());
        }
        let mut out = String::with_capacity(text.len());
        for seg in split(self.grammar, text) {
            match seg {
                Seg::Text(t) => out.push_str(t),
                Seg::Calls(calls, _) => out.push_str(&(self.render)(&calls)?),
            }
        }
        Ok(out)
    }
}

// ─── DEFAULT: our pure JSON ──────────────────────────────────────────────────

/// Whether a value starting at `json` that does not parse was written as one of our calls:
/// it names one of our tools first, or opens with its `arguments`.
fn ours(g: &Grammar, json: &str) -> bool {
    match g.named(json) {
        Some(n) => g.tool_id(n).is_some(),
        None => json.strip_prefix('{').is_some_and(|r| {
            r.trim_start().strip_prefix('"').is_some_and(|k| {
                k.strip_prefix(g.key("arguments"))
                    .is_some_and(|q| q.starts_with('"'))
            })
        }),
    }
}

/// What a whole top-level JSON value is as a call: an object whose FIRST key is `name` or
/// `arguments`, naming one of our tools, or any name with `arguments` (a wrong tool is a
/// call attempt: the router names the fault). Anything else is prose.
fn call_body(g: &Grammar, v: &Value) -> Option<Body> {
    let obj = v.as_object()?;
    let first = obj.keys().next()?;
    let (name_key, args_key) = (g.key("name"), g.key("arguments"));
    if first != name_key && first != args_key {
        return None;
    }
    let args = obj.get(args_key);
    match obj.get(name_key).and_then(Value::as_str) {
        Some(n) if args.is_some() => Some(Body::Call(Call {
            name: n.to_string(),
            arguments: args.cloned().expect("checked"),
        })),
        // one of our tools with no arguments is a call written wrong, not one with `{}` (no fallback)
        Some(n) if g.tool_id(n).is_some() => Some(Body::Bad(
            crate::model_format::texts::FAULT_NO_ARGUMENTS.to_string(),
        )),
        Some(_) => None,
        None if args.is_some() => Some(Body::Bad(
            crate::model_format::texts::FAULT_NO_TOOL.to_string(),
        )),
        None => None,
    }
}

/// The byte offset in `json` a parse error points at (its line and column).
fn error_at(json: &str, e: &serde_json::Error) -> usize {
    let mut at = 0usize;
    for (n, line) in json.split_inclusive('\n').enumerate() {
        if n + 1 == e.line() {
            at += e.column().min(line.len());
            break;
        }
        at += line.len();
    }
    let mut at = at.clamp(1, json.len());
    while !json.is_char_boundary(at) {
        at += 1;
    }
    at
}

/// Our own pure-JSON form, written in the grammar `g`.
pub fn default_dialect(g: &'static Grammar) -> Dialect {
    Dialect {
        id: DEFAULT_ID,
        render: Box::new(move |calls| {
            Ok(calls
                .iter()
                .map(|c| render_one(g, c))
                .collect::<Vec<_>>()
                .join("\n"))
        }),
        marker: Box::new(move |text| !starts_of(g, text).is_empty()),
        starts: Box::new(move |text| starts_of(g, text)),
        grammar: g,
        parse: Box::new(move |text| {
            let (mut prose, mut calls, mut at) = (String::new(), vec![], 0usize);
            for f in scan(g, text) {
                prose.push_str(&text[at..f.start]);
                at = f.end;
                match f.body {
                    Body::Call(c) => calls.push(c),
                    Body::Bad(why) => return Err(why),
                    Body::Open => return Err(crate::model_format::texts::FAULT_CUT.to_string()),
                }
            }
            prose.push_str(&text[at..]);
            Ok((prose, calls))
        }),
    }
}

/// The first place at or after `from` where a call-shaped value starts (code not
/// considered): for readers that skip a call's JSON, and for defang.
pub(crate) fn next_call(g: &Grammar, text: &str, from: usize) -> Option<usize> {
    walk(g, text, from, true).first().map(|f| f.start)
}

/// Where calls of ours start in `text` (code and thinking excluded).
fn starts_of(g: &Grammar, text: &str) -> Vec<usize> {
    scan(g, text).into_iter().map(|f| f.start).collect()
}

/// One call as our form writes it: its JSON object, nothing around it.
pub fn render_one(g: &Grammar, c: &Call) -> String {
    let mut m = Map::new();
    m.insert(g.key("name").to_string(), Value::String(c.name.clone()));
    m.insert(g.key("arguments").to_string(), c.arguments.clone());
    Value::Object(m).to_string()
}

/// What a stretch of text that opened as our form holds.
#[derive(Debug, Clone, PartialEq)]
pub enum Body {
    /// A call, whole.
    Call(Call),
    /// A call written wrong: why.
    Bad(String),
    /// A call cut off: the text ended inside its JSON.
    Open,
}

/// One place in a text where our form was written.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    /// Byte index of the call's `{`.
    pub start: usize,
    /// Byte index just past its closing `}` (or the end of the text, when cut).
    pub end: usize,
    /// What it holds.
    pub body: Body,
}

/// Every call-shaped TOP-LEVEL JSON value in `text`, code included, in order: the raw
/// walk. A value nested inside another (`[{"name":…}]`, a record holding a call) is never
/// a call. `first`: stop at the first one.
fn walk(g: &Grammar, text: &str, from: usize, first: bool) -> Vec<Found> {
    let mut out = Vec::new();
    let mut i = from;
    while let Some(off) = text.get(i..).and_then(|r| r.find(['{', '['])) {
        let start = i + off;
        let json = &text[start..];
        let mut de = serde_json::Deserializer::from_str(json).into_iter::<Value>();
        match de.next() {
            Some(Ok(v)) => {
                let end = start + de.byte_offset();
                if let Some(body) = call_body(g, &v) {
                    out.push(Found { start, end, body });
                }
                // whatever it holds is inside it
                i = end;
            }
            Some(Err(e)) if ours(g, json) => {
                if e.is_eof() {
                    out.push(Found {
                        start,
                        end: text.len(),
                        body: Body::Open,
                    });
                    break;
                }
                // the block shown back runs to the end of its line (no fill: it is judged on the text as written)
                let end = text[start..]
                    .find('\n')
                    .map_or(text.len(), |p| start + p)
                    .max(start + error_at(json, &e));
                out.push(Found {
                    start,
                    end,
                    body: Body::Bad(format!("{}{e}", crate::model_format::texts::FAULT_NOT_JSON)),
                });
                i = end;
            }
            Some(Err(e)) if e.is_eof() => break,
            _ => i = start + 1,
        }
        if first && !out.is_empty() {
            break;
        }
    }
    out
}

/// Every call of ours in `text`, in order. A call is a top-level JSON object naming one
/// of our tools; it ends at its closing brace. One written inside code (a fence, a
/// backtick span) or inside thinking is a mention, not a call — whatever the form — and
/// text before a stray `</think>` is thinking too: only the answer holds calls.
pub fn scan(g: &Grammar, text: &str) -> Vec<Found> {
    let found = walk(g, text, crate::think::stray_end(g, text), false);
    if found.is_empty() {
        return found;
    }
    // each whole call filled with a mark, so a backtick inside its JSON opens no code span,
    // then code and thinking blanked: a mark that survives is a call outside code. A broken
    // or cut one is judged on the text as written (its fill would swallow a closing backtick).
    let mut fill = String::with_capacity(text.len());
    let mut at = 0usize;
    for f in found.iter().filter(|f| matches!(f.body, Body::Call(_))) {
        fill.push_str(&text[at..f.start]);
        fill.extend(text[f.start..f.end].chars().flat_map(|c| {
            if c == '\n' {
                vec!['\n']
            } else {
                vec!['x'; c.len_utf8()]
            }
        }));
        at = f.end;
    }
    fill.push_str(&text[at..]);
    // a broken or cut call is judged on the same mask, its own text unfilled: a backtick
    // inside an earlier whole call cannot hide it
    let masked = crate::tool_parse::markup::code_masked(g, &fill);
    found
        .into_iter()
        .filter(|f| match f.body {
            Body::Call(_) => masked.as_bytes().get(f.start) == Some(&b'x'),
            _ => masked.as_bytes().get(f.start) == Some(&b'{'),
        })
        .collect()
}

/// A piece of a stored text.
#[derive(Debug, Clone, PartialEq)]
pub enum Seg<'a> {
    /// Prose, thinking, and anything that opened as a call and was not one, as written.
    Text(&'a str),
    /// A run of whole calls with only white space between them, and the text they were
    /// written as.
    Calls(Vec<Call>, &'a str),
}

/// A stored text as prose and runs of our calls, in order.
pub fn split<'a>(g: &Grammar, text: &'a str) -> Vec<Seg<'a>> {
    let mut out = Vec::new();
    let mut at = 0usize;
    // the open run: (first start, last end, calls)
    let mut run: Option<(usize, usize, Vec<Call>)> = None;
    let flush =
        |out: &mut Vec<Seg<'a>>, run: &mut Option<(usize, usize, Vec<Call>)>, at: &mut usize| {
            if let Some((s, e, calls)) = run.take() {
                if *at < s {
                    out.push(Seg::Text(&text[*at..s]));
                }
                out.push(Seg::Calls(calls, &text[s..e]));
                *at = e;
            }
        };
    // only calls at the top level: one inside a tag (a native `<tool_call>{…}`) is not ours
    for s in crate::tool_parse::markup::scan(g, text) {
        if s.wrapper.is_some() {
            continue;
        }
        let f = s.found;
        let Body::Call(c) = f.body else { continue };
        match run.as_mut() {
            Some((_, e, calls)) if text[*e..f.start].trim().is_empty() => {
                calls.push(c);
                *e = f.end;
            }
            _ => {
                flush(&mut out, &mut run, &mut at);
                run = Some((f.start, f.end, vec![c]));
            }
        }
    }
    flush(&mut out, &mut run, &mut at);
    if at < text.len() {
        out.push(Seg::Text(&text[at..]));
    }
    out
}

// ─── XML: our own form's exact twin ──────────────────────────────────────────

/// One call in XML, in the grammar `g`: each argument its own parameter, its value the
/// argument's JSON text with markup escaped ([`Grammar::escape`]), so no value holds a tag.
/// A name or a key holding `"`, `<` or `>` cannot be written.
fn xml_one(g: &Grammar, c: &Call) -> Result<String, String> {
    let bad = |s: &str| s.contains(['"', '<', '>']) || s.contains(g.name_close());
    if bad(&c.name) {
        return Err(
            crate::REFUSALS.render("dialect.xml_name_markup", &[("name", &c.name.to_string())])
        );
    }
    let args = c.arguments.as_object().ok_or_else(|| {
        crate::REFUSALS
            .text("dialect.xml_args_not_object")
            .to_string()
    })?;
    let mut out = format!("{}{}{}\n", g.call_open(), c.name, g.name_close());
    for (k, v) in args {
        if bad(k) {
            return Err(crate::REFUSALS.render("dialect.xml_arg_markup", &[("k", &k.to_string())]));
        }
        out.push_str(&format!(
            "{}{k}{}{}{}\n",
            g.argument_open(),
            g.name_close(),
            g.escape(&v.to_string()),
            g.argument_close()
        ));
    }
    out.push_str(g.call_close());
    Ok(out)
}

/// The body of one XML call (the text between the opener's name and the closer) as its
/// arguments: only parameters and white space, each key once; `None` for any other body.
/// A value that is no JSON text is kept as its string, as written — unless it opens as
/// JSON (`{` or `[`): that is a JSON value written wrong, and its parse error is the fault
/// (a string would only fail later, naming the key's type and not what broke).
fn xml_args(g: &Grammar, body: &str) -> Option<Result<Value, String>> {
    let mut args = Map::new();
    let mut rest = body.trim_start();
    while !rest.is_empty() {
        let (key, after) = rest
            .strip_prefix(g.argument_open())?
            .split_once(g.name_close())?;
        let (raw, after) = after.split_once(g.argument_close())?;
        let v = match serde_json::from_str::<Value>(raw) {
            Ok(v) => v,
            Err(e) if raw.trim_start().starts_with(['{', '[']) => {
                // one whole value and then more (a closer too many): name that text, so the
                // fault says what to remove and not only a column
                let mut de = serde_json::Deserializer::from_str(raw).into_iter::<Value>();
                if let Some(Ok(_)) = de.next() {
                    let tail = raw[de.byte_offset()..].trim();
                    let tail: String = tail.chars().take(40).collect();
                    return Some(Err(crate::model_format::fill(
                        crate::model_format::texts::FAULT_PARAM_TAIL,
                        &[("key", key), ("tail", &tail)],
                    )));
                }
                let error = e.to_string();
                return Some(Err(crate::model_format::fill(
                    crate::model_format::texts::FAULT_PARAM_NOT_JSON,
                    &[("key", key), ("error", &error)],
                )));
            }
            Err(_) => Value::String(raw.to_string()),
        };
        if args.insert(key.to_string(), v).is_some() {
            return None;
        }
        rest = after.trim_start();
    }
    Some(Ok(Value::Object(args)))
}

/// A call opener `head` (the text after `call_open`) closed on itself: the name ends with
/// `name_close` written as an empty element (`">` → `"/>`), before any plain `name_close`.
/// Its name and the length of name plus closer.
fn self_closed<'a>(g: &Grammar, head: &'a str) -> Option<(&'a str, usize)> {
    let shut = format!("{}/>", g.name_close().strip_suffix('>')?);
    let s = head.find(&shut)?;
    if head.find(g.name_close()).is_some_and(|n| n < s) {
        return None;
    }
    Some((&head[..s], s + shut.len()))
}

/// Where each XML call opens in `text`.
fn xml_starts(g: &Grammar, text: &str) -> Vec<usize> {
    text.match_indices(g.call_open()).map(|(i, _)| i).collect()
}

/// Our own form's XML twin, written in the grammar `g`.
pub fn xml_dialect(g: &'static Grammar) -> Dialect {
    Dialect {
        id: XML_ID,
        render: Box::new(move |calls| {
            calls
                .iter()
                .map(|c| xml_one(g, c))
                .collect::<Result<Vec<_>, _>>()
                .map(|v| v.join("\n"))
        }),
        marker: Box::new(move |text| text.contains(g.call_open())),
        starts: Box::new(move |text| xml_starts(g, text)),
        grammar: g,
        parse: Box::new(move |text| {
            let (mut prose, mut calls, mut at) = (String::new(), vec![], 0usize);
            let blocks = xml_starts(g, text);
            for &o in &blocks {
                if o < at {
                    continue;
                }
                prose.push_str(&text[at..o]);
                let head = &text[o + g.call_open().len()..];
                // A SELF-CLOSING CALL (`<invoke name="done"/>`, as XML writes an empty
                // element) is that call with no arguments
                if let Some((name, len)) = self_closed(g, head) {
                    calls.push(Call {
                        name: name.to_string(),
                        arguments: Value::Object(Map::new()),
                    });
                    at = o + g.call_open().len() + len;
                    continue;
                }
                let (name, body) = head
                    .split_once(g.name_close())
                    .ok_or_else(|| crate::model_format::texts::FAULT_CUT.to_string())?;
                let end = body
                    .find(g.call_close())
                    .ok_or_else(|| crate::model_format::texts::FAULT_CUT.to_string())?;
                // a block whose body is no parameters is not read, as a native parser leaves it
                match xml_args(g, &body[..end]) {
                    Some(Ok(arguments)) => calls.push(Call {
                        name: name.to_string(),
                        arguments,
                    }),
                    Some(Err(fault)) => return Err(fault),
                    None => {}
                }
                at = o
                    + g.call_open().len()
                    + name.len()
                    + g.name_close().len()
                    + end
                    + g.call_close().len();
            }
            prose.push_str(&text[at..]);
            // THE UNREAD BLOCK (decision 10), as for a crate dialect
            if calls.len() < blocks.len() {
                let (read, blocks) = (calls.len().to_string(), blocks.len().to_string());
                return Err(crate::model_format::fill(
                    crate::model_format::texts::FAULT_BLOCKS,
                    &[("read", &read), ("blocks", &blocks)],
                ));
            }
            Ok((prose, calls))
        }),
    }
}

// ─── CRATE: the crate parses, the model's own template renders ───────────────

/// The argument keys that travel as JSON strings (typed values survive every format): a
/// `send`'s `routing` and `payload`, as the grammar `g` writes them.
fn as_string(g: &Grammar) -> [&str; 2] {
    [g.key("routing"), g.key("payload")]
}

/// Our arguments as a native template is given them: `routing`/`payload` as JSON text, and
/// EVERY string argument as a JSON string literal — all with markup escaped, so no format
/// that reads or unescapes markup in a value can change it (owner, 2026-12-03).
/// `routing`/`payload` travel as JSON text, every string argument as a JSON string literal
/// — all with markup escaped (owner, 2026-12-03). Numbers, booleans and null stay as they are.
fn encode(g: &Grammar, args: &Value) -> Result<Value, String> {
    let mut m = args
        .as_object()
        .cloned()
        .ok_or_else(|| crate::REFUSALS.text("dialect.args_not_object").to_string())?;
    for (k, v) in m.iter_mut() {
        if as_string(g).contains(&k.as_str()) || v.is_string() {
            *v = Value::String(g.escape(&v.to_string()));
        }
    }
    Ok(Value::Object(m))
}

/// A JSON value as a template value. Built by hand: serde's arbitrary-precision numbers
/// would reach a template as a map (`{"$serde_json::private::Number": "13"}`).
fn mj(v: &Value) -> minijinja::Value {
    match v {
        Value::Null => minijinja::Value::from(()),
        Value::Bool(b) => minijinja::Value::from(*b),
        Value::Number(n) => n
            .as_i64()
            .map(minijinja::Value::from)
            .or_else(|| n.as_u64().map(minijinja::Value::from))
            .or_else(|| n.as_f64().map(minijinja::Value::from))
            .unwrap_or_else(|| minijinja::Value::from(n.to_string())),
        Value::String(s) => minijinja::Value::from(s.as_str()),
        Value::Array(a) => minijinja::Value::from(a.iter().map(mj).collect::<Vec<_>>()),
        Value::Object(o) => minijinja::Value::from_iter(o.iter().map(|(k, v)| (k.clone(), mj(v)))),
    }
}

/// The inverse of [`encode`]: each argument's JSON text back to its value. A value a model
/// wrote raw (no JSON text) stays as written.
fn decode(g: &Grammar, mut args: Value) -> Value {
    let as_str = as_string(g);
    if let Some(m) = args.as_object_mut() {
        for (k, v) in m.iter_mut() {
            let Value::String(s) = &*v else { continue };
            match serde_json::from_str::<Value>(s) {
                Ok(o @ Value::Object(_)) if as_str.contains(&k.as_str()) => *v = o,
                // a string literal back to its string (a format that decodes it itself already did)
                Ok(t @ Value::String(_)) if !as_str.contains(&k.as_str()) => *v = t,
                _ => {}
            }
        }
    }
    args
}

/// The tool schema the crate is given, in the grammar `g`: every key a string (the
/// [`as_string`] keys) or untyped.
fn tools(g: &Grammar) -> Vec<openai_protocol::common::Tool> {
    // the text arguments of the control tools are strings too (`reason`, `answer`, `text`,
    // `summary`, and `of`, the row a `keep` names, which the router reads from a string): a
    // native format must not read `42` or `{"a":1}` in them as a number or an object
    let props: Map<String, Value> = as_string(g)
        .iter()
        .chain(&crate::grammar::FIELDS[..5])
        .map(|k| (k.to_string(), json!({"type": "string"})))
        .collect();
    g.tools()
        .into_iter()
        .map(|n| serde_json::from_value(json!({"type": "function", "function": {"name": n, "parameters": {"type": "object", "properties": props}}})).expect("a tool schema"))
        .collect()
}

/// The stand-in a typed dialect's call `i` carries through its template (see `render`).
fn args_marker(i: usize) -> String {
    format!("\u{2063}ARGS{i}\u{2063}")
}

fn env_for(template: &'static str) -> Environment<'static> {
    let mut env = Environment::new();
    minijinja_contrib::add_to_environment(&mut env);
    env.set_unknown_method_callback(minijinja_contrib::pycompat::unknown_method_callback);
    env.add_function("raise_exception", |m: String| -> Result<String, Error> {
        Err(Error::new(ErrorKind::InvalidOperation, m))
    });
    env.add_function("strftime_now", |_f: String| -> String { String::new() });
    env.add_filter(
        "tojson",
        |v: minijinja::Value, _kw: minijinja::value::Kwargs| -> Result<String, Error> {
            serde_json::to_value(&v)
                .map(|j| j.to_string())
                .map_err(|e| Error::new(ErrorKind::InvalidOperation, e.to_string()))
        },
    );
    env.add_template_owned("chat", strip_hf_tags(template))
        .expect("a bundled template loads");
    env
}

/// HF-only no-op tags minijinja does not know (`{% generation %}` assistant-mask markers).
fn strip_hf_tags(t: &str) -> String {
    let (mut out, mut rest) = (String::new(), t);
    while let Some(i) = rest.find("{%") {
        let Some(j) = rest[i..].find("%}") else { break };
        let tag = &rest[i..i + j + 2];
        let inner = tag
            .trim_start_matches("{%")
            .trim_end_matches("%}")
            .trim_matches(|c: char| c == '-' || c.is_whitespace());
        out.push_str(&rest[..i]);
        if inner != "generation" && inner != "endgeneration" {
            out.push_str(tag);
        }
        rest = &rest[i + j + 2..];
    }
    out.push_str(rest);
    out
}

/// Where the call block that starts at `start` of `text` ends, once its end has arrived:
/// our form's JSON value closed, or a native block's closer (the first after its start;
/// the pair whose opener stands at `start` when one does, any pair inside a section).
/// `None` while it is still forming. Every bundled form, the markup of [`native_blocks`].
pub(crate) fn block_end(d: &Dialect, text: &str, start: usize) -> Option<usize> {
    let rest = text.get(start..)?;
    if d.id == DEFAULT_ID {
        return scan(d.grammar, rest)
            .first()
            .filter(|f| !matches!(f.body, Body::Open))
            .map(|f| start + f.end);
    }
    let blocks = native_blocks(d.grammar);
    let own: Vec<&(&str, &str)> = blocks
        .iter()
        .filter(|(open, _)| rest.starts_with(open))
        .collect();
    let pairs = if own.is_empty() {
        blocks.iter().collect()
    } else {
        own
    };
    pairs
        .into_iter()
        .filter_map(|(open, close)| {
            let from = if rest.starts_with(open) {
                open.len()
            } else {
                0
            };
            rest[from..]
                .find(close)
                .map(|i| start + from + i + close.len())
        })
        .min()
}

/// The call blocks of `text` at its top level, in written order: (start, end) of each. A
/// block that starts at its own opener (our JSON value, a native block) ends where
/// [`block_end`] puts it, so a call quoted inside one of its values opens no block of its
/// own; with no closer after it in the text (a form whose block ends with its message), at
/// the next block start. A call inside a section of calls ends at the section's end or
/// where the next one starts, whichever comes first, the last one at the end of `text`.
/// The second value: where the last block, at its own opener, starts when its end never
/// arrives (its boundaries cannot be read) and it does not read to the end of `text`
/// either (an XML call closed on itself does); it is in no block.
pub(crate) fn top_blocks(d: &Dialect, text: &str) -> (Vec<(usize, usize)>, Option<usize>) {
    let starts = (d.starts)(text);
    let openers = native_blocks(d.grammar);
    let own = |s: usize| {
        d.id == DEFAULT_ID || openers.iter().any(|(open, _)| text[s..].starts_with(open))
    };
    let (mut blocks, mut from) = (Vec::new(), 0usize);
    for (i, &s) in starts.iter().enumerate() {
        if s < from {
            continue;
        }
        let next = starts.get(i + 1).copied();
        let end = match (own(s), block_end(d, text, s)) {
            (true, Some(e)) => e,
            // a native form whose block ends with its message (no closer in the text): at
            // the next start
            (true, None) => match next.filter(|_| d.id != DEFAULT_ID) {
                Some(n) => n,
                None if (d.parse)(&text[s..]).is_ok_and(|(_, calls)| !calls.is_empty()) => {
                    text.len()
                }
                None => return (blocks, Some(s)),
            },
            // inside a section: at the section's end or the next call, whichever comes first
            (false, e) => e.into_iter().chain(next).min().unwrap_or(text.len()),
        };
        blocks.push((s, end));
        from = end;
    }
    (blocks, None)
}

/// Whether `text` holds the closer of a native call block ([`native_blocks`]).
#[cfg(test)]
pub(crate) fn closes_block(g: &Grammar, text: &str) -> bool {
    native_blocks(g)
        .iter()
        .any(|(_, close)| text.contains(close))
}

/// The start of every tool marker in `text`, in order: the last one is found by bisection
/// (the suffixes that hold a marker are a prefix of the char starts), then the text before
/// it is searched again.
fn marker_starts(marker: &MarkerFn, text: &str) -> Vec<usize> {
    let (mut out, mut upto) = (Vec::new(), text);
    while marker(upto) {
        let starts: Vec<usize> = upto.char_indices().map(|(i, _)| i).collect();
        let (mut lo, mut hi) = (0usize, starts.len());
        while lo + 1 < hi {
            let mid = (lo + hi) / 2;
            if marker(&upto[starts[mid]..]) {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        out.push(starts[lo]);
        upto = &upto[..starts[lo]];
    }
    out.reverse();
    out
}

fn crate_dialect(
    id: &'static str,
    parser: &'static str,
    template: &'static str,
    per_call: &'static str,
    g: &'static Grammar,
) -> Dialect {
    // A JSON-BODIED FORMAT (the `qwen` parser: `<tool_call>{json}</tool_call>`, granite, qwen3,
    // qwen25) keeps every value's type itself: its arguments go to the template as the
    // objects they are, as its own `tojson` writes them, never as JSON text in a string
    let typed = parser == "qwen";
    let env = env_for(template);
    // FIXED PER DIALECT, computed once, exactly (no guess): a template only appends, so
    // `[user]` written alone is a prefix of `[user, assistant]`; a plain answer written after
    // it gives the assistant turn's HEADER (before its text) and END (after it). Any template
    // that breaks this is a fault of the dialect, never a stand-in.
    let tl = json!(tools(g));
    let user = json!({"role": "user", "content": "go"});
    let go = move |env: &Environment<'static>, msgs: Value, gen: bool| -> Result<String, Error> {
        env.get_template("chat")?.render(
            context! { messages => mj(&msgs), tools => mj(&tl), add_generation_prompt => gen },
        )
    };
    const MARK: &str = "\u{2063}MARK\u{2063}";
    let fixed: Result<(String, String, String, Option<String>), String> = (|| {
        let lead = go(&env, json!([user.clone()]), false).map_err(|e| {
            crate::REFUSALS.render(
                "dialect.user_turn",
                &[("id", &id.to_string()), ("e", &e.to_string())],
            )
        })?;
        // what the generation prompt adds after the user turn: the part of a turn the model
        // does not write itself (`<|message_model|>`), when the prompt extends the user turn
        let gen = go(&env, json!([user.clone()]), true).map_err(|e| {
            crate::REFUSALS.render(
                "dialect.gen_prompt",
                &[("id", &id.to_string()), ("e", &e.to_string())],
            )
        })?;
        let gen_head = gen.strip_prefix(lead.as_str()).map(str::to_string); // empty: the model writes the whole turn itself (Inkling)
        let plain = go(
            &env,
            json!([user.clone(), {"role": "assistant", "content": MARK}]),
            false,
        )
        .map_err(|e| {
            crate::REFUSALS.render(
                "dialect.plain_answer",
                &[("id", &id.to_string()), ("e", &e.to_string())],
            )
        })?;
        let turn = plain.strip_prefix(lead.as_str()).ok_or_else(|| {
            crate::REFUSALS.render("dialect.not_prefix_conv", &[("id", &id.to_string())])
        })?;
        let (head, end) = turn.split_once(MARK).ok_or_else(|| {
            crate::REFUSALS.render("dialect.plain_loses", &[("id", &id.to_string())])
        })?;
        Ok((lead, head.to_string(), end.to_string(), gen_head))
    })();
    // the shapes of an assistant turn, tried in this fixed order (templates differ): the
    // first one a template takes is the render — a pure function of the calls
    const SHAPES: [(bool, &str); 4] = [(false, ""), (true, ""), (false, " "), (true, " ")];
    // A CALL SET'S NATIVE TEXT NEVER CHANGES: each one is rendered once per process, the
    // cache bounded by bytes (a call set may hold a whole file)
    let cache: std::sync::Mutex<(std::collections::HashMap<String, String>, usize)> =
        std::sync::Mutex::new((std::collections::HashMap::new(), 0));
    const CACHE_BYTES: usize = 32 << 20;
    let render = move |calls: &[Call]| -> Result<String, String> {
        let (lead, head, end, gen_head) = fixed.as_ref().map_err(Clone::clone)?;
        let key = serde_json::to_string(
            &calls
                .iter()
                .map(|c| (&c.name, &c.arguments))
                .collect::<Vec<_>>(),
        )
        .expect("calls serialize");
        if let Some(hit) = cache.lock().expect("render cache").0.get(&key) {
            return Ok(hit.clone());
        }
        let encoded: Vec<Value> = calls
            .iter()
            // typed: a marker per call, replaced below by the arguments object's own JSON text
            // (key order kept, markup escaped) — whether the template writes a string argument
            // as given (granite) or through `tojson` (qwen)
            .enumerate()
            .map(|(i, c)| {
                if typed {
                    c.arguments
                        .as_object()
                        .map(|_| Value::String(args_marker(i)))
                        .ok_or_else(|| crate::REFUSALS.text("dialect.args_not_object").to_string())
                } else {
                    encode(g, &c.arguments)
                }
            })
            .collect::<Result<_, _>>()?;
        let tc = |as_str: bool| -> Value {
            Value::Array(calls.iter().zip(&encoded).enumerate().map(|(i, (c, a))| {
                let a = a.clone();
                json!({"id": format!("functions.{}:{i}", c.name), "type": "function", "function": {"name": c.name, "arguments": if as_str { json!(a.to_string()) } else { a }}})
            }).collect())
        };
        // the assistant turn holding the calls: the shape this template took last first
        let mut full = Err(String::new());
        for (as_str, content) in SHAPES {
            if let Ok(s) = go(
                &env,
                json!([user.clone(), {"role": "assistant", "content": content, "tool_calls": tc(as_str)}]),
                false,
            ) {
                full = Ok(s);
                break;
            }
        }
        let full = full.map_err(|_| {
            crate::REFUSALS.render("dialect.template_refuses", &[("id", &id.to_string())])
        })?;
        // the calls' text: the turn past the user turn and the assistant header, before its end
        let turn = full.strip_prefix(lead.as_str()).ok_or_else(|| {
            crate::REFUSALS.render("dialect.not_prefix_call", &[("id", &id.to_string())])
        })?;
        // two exact rules: the plain turn's header, or (a template that writes the role token
        // on every part, Inkling) the part the generation prompt writes for the model
        let body = turn
            .strip_prefix(head.as_str())
            .or_else(|| gen_head.as_deref().and_then(|g| turn.strip_prefix(g)))
            .ok_or_else(|| {
                crate::REFUSALS.render("dialect.call_opens", &[("id", &id.to_string())])
            })?;
        let body = body.strip_suffix(end.as_str()).ok_or_else(|| {
            crate::REFUSALS.render("dialect.call_ends", &[("id", &id.to_string())])
        })?;
        // an empty thought the template writes before the calls (`<think></think>`) is no part of them
        let mut out = body.trim();
        for (open, close) in thought_tags() {
            out = out
                .strip_prefix(open)
                .and_then(|r| r.trim_start().strip_prefix(close))
                .map_or(out, str::trim_start);
        }
        let mut out = out.to_string();
        if typed {
            for (i, c) in calls.iter().enumerate() {
                let (m, text) = (args_marker(i), g.escape(&c.arguments.to_string()));
                let quoted = Value::String(m.clone()).to_string();
                out = if out.contains(&quoted) {
                    out.replacen(&quoted, &text, 1)
                } else {
                    out.replacen(&m, &text, 1)
                };
            }
        }
        let size = key.len() + out.len();
        if size > CACHE_BYTES / 4 {
            return Ok(out);
        }
        let mut c = cache.lock().expect("render cache");
        if c.1 + size > CACHE_BYTES {
            c.0.clear();
            c.1 = 0;
        }
        c.1 += size;
        c.0.insert(key, out.clone());
        Ok(out)
    };
    let factory = ParserFactory::new();
    let parse = move |text: &str| -> Result<(String, Vec<Call>), String> {
        // a hermes JSON body naming a tool with no `arguments` is malformed, as in our form
        // (the crate would read it as `{}`; owner, 2026-12-03)
        if parser == "qwen" {
            let mut at = 0usize;
            let open = hermes_open();
            while let Some(o) = text[at..].find(open).map(|r| at + r + open.len()) {
                let body = text[o..].trim_start();
                if let Some(Ok(v)) = serde_json::Deserializer::from_str(body)
                    .into_iter::<Value>()
                    .next()
                {
                    if v.get("name").is_some() && v.get("arguments").is_none() {
                        return Err(crate::model_format::texts::FAULT_NO_ARGUMENTS.to_string());
                    }
                }
                at = o;
            }
        }
        let p = factory.registry().create_parser(parser).ok_or_else(|| {
            crate::REFUSALS.render("dialect.no_parser", &[("parser", &parser.to_string())])
        })?;
        // tool-parser is pinned `=1.11.0`; its `parse_complete_with_tools` awaits nothing (every
        // dialect round trip in `tests.rs` finishes at once). A bump re-checks that: a parser that
        // awaits would read as "did not finish" here, and the round trips fail.
        let out = p
            .parse_complete_with_tools(text, &tools(g))
            .now_or_never()
            .ok_or(crate::REFUSALS.text("dialect.parser_unfinished"))?;
        let (prose, items) = out.map_err(|e| e.to_string())?;
        let calls = items
            .into_iter()
            .map(|c| {
                let args: Value = serde_json::from_str(&c.function.arguments).map_err(|e| {
                    format!("{}{e}", crate::model_format::texts::FAULT_ARGS_NOT_JSON)
                })?;
                Ok(Call {
                    name: c.function.name,
                    arguments: if typed { args } else { decode(g, args) },
                })
            })
            .collect::<Result<_, String>>()?;
        Ok((prose, calls))
    };
    let probe = ParserFactory::new().registry().create_parser(parser);
    let marker =
        move |text: &str| -> bool { probe.as_ref().is_some_and(|p| p.has_tool_markers(text)) };
    let probe = ParserFactory::new().registry().create_parser(parser);
    let has =
        move |text: &str| -> bool { probe.as_ref().is_some_and(|p| p.has_tool_markers(text)) };
    let starts = Arc::new(move |text: &str| -> Vec<usize> {
        if per_call.is_empty() {
            marker_starts(&has, text)
        } else {
            text.match_indices(per_call).map(|(i, _)| i).collect()
        }
    });
    // THE UNREAD BLOCK (decision 10): a crate parser leaves a block it cannot read as prose
    // or skips it, so a block no call came out of is a malformed call, never a silent loss
    let parse = {
        let starts = Arc::clone(&starts);
        move |text: &str| -> Result<(String, Vec<Call>), String> {
            let (prose, calls) = parse(text)?;
            let blocks = starts(text).len();
            if calls.len() < blocks {
                let (read, blocks) = (calls.len().to_string(), blocks.to_string());
                return Err(crate::model_format::fill(
                    crate::model_format::texts::FAULT_BLOCKS,
                    &[("read", &read), ("blocks", &blocks)],
                ));
            }
            Ok((prose, calls))
        }
    };
    Dialect {
        id,
        render: Box::new(render),
        parse: Box::new(parse),
        marker: Box::new(marker),
        starts: Box::new(move |t| starts(t)),
        grammar: g,
    }
}

/// A fresh build of the declared dialect `id` (an empty render cache), for tests.
#[cfg(test)]
pub(crate) fn crate_dialect_for_test(id: &str) -> Dialect {
    let (_, _, src) = DIALECTS
        .iter()
        .find(|(i, _, _)| *i == id)
        .expect("declared");
    match src {
        Source::Crate {
            parser,
            template,
            per_call,
        } => crate_dialect(
            DIALECTS.iter().find(|(i, _, _)| *i == id).unwrap().0,
            parser,
            template,
            per_call,
            Grammar::shipped(),
        ),
        _ => panic!("not a crate dialect"),
    }
}

pub mod prompt;

#[cfg(test)]
pub(crate) mod written;

#[cfg(test)]
mod tests;
