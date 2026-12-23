//! THE DIALECT LAYER: our messages ↔ the text a model writes and reads.
//!
//! A call is PURE JSON: `{"name": …, "arguments": {"routing": {…}, "type": …, …}}` ([`Call`]):
//! two levels, so what closes it is short.
//! [`for_model`] picks the chat's [`Dialect`] — two functions, `read` (what the model wrote,
//! finished or still coming → its parts, the calls as our JSON) and `write` (our text and
//! calls → what the model reads) — declared once in [`DIALECTS`], first match wins:
//! - MODEL ([`model`]): the `tool-parser` crate reads; the model's OWN chat template (bundled
//!   under `templates/`, rendered with minijinja) writes. A format whose arguments are texts
//!   ([`Holds::Texts`]) holds the verb and its arguments in one JSON object, so their types
//!   stay marked ([`native::held`]).
//! - OUR OWN, for every model not declared (hosted Claude, Gemini, GPT included: they are
//!   taught it): `json` ([`json`]) and `xml` ([`xml`]), picked by the CHAT's record's
//!   `call_form` ([`CALL_FORM`], #1149); absent: `json`.
//!
//! What a call looks like in a text is known here only: the rest of the crate asks
//! [`Dialect::read`] for the parts ([`parts`]) and works on them.

use std::sync::{Arc, OnceLock};

use serde_json::Value;

use crate::grammar::Grammar;
use fantastic_kernel::typing::object_from_text;

mod framed;
pub(crate) mod json;
pub(crate) mod markup;
mod model;
mod native;
mod notation;
pub mod parts;
mod strays;
pub(crate) mod xml;

pub(crate) use json::next_call;
pub use json::{render_one, scan, split, Body, Found, Seg};
use native::per_call_marker;
pub use parts::{Foreign, Part, Say, What};

/// One call, pure JSON, AS WRITTEN: its names are the grammar's ([`Grammar`]).
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    /// The tool's name as written (the grammar's `tools`).
    pub name: String,
    /// Its arguments: a `send`'s are the grammar's `routing`, and beside it the verb (`type`)
    /// and the verb's own arguments.
    pub arguments: Value,
}

impl Call {
    /// The call `name` as a form that is JSON holds it: `arguments`, or the `routing` in
    /// them, written as its JSON text is the object the text holds.
    pub(crate) fn of_json(g: &Grammar, name: &str, mut arguments: Value) -> Self {
        object_from_text(&mut arguments);
        if let Some(routing) = arguments.get_mut(g.key("routing")) {
            object_from_text(routing);
        }
        Self {
            name: name.to_string(),
            arguments,
        }
    }

    /// The `send` of `payload` (a verb, and its arguments) along `routing`, in the grammar `g`.
    pub(crate) fn send(g: &Grammar, routing: Value, payload: &Value) -> Self {
        let mut arguments = serde_json::Map::new();
        arguments.insert(g.key("routing").to_string(), routing);
        if let Value::Object(payload) = payload {
            arguments.extend(crate::tool_parse::from_call::payload_of(g, payload));
        }
        Self {
            name: g.tool("send").to_string(),
            arguments: Value::Object(arguments),
        }
    }
}

type CallsFn = dyn Fn(&[Call]) -> Result<String, String> + Send + Sync;
type ReplyFn = dyn Fn(&Value) -> Result<String, String> + Send + Sync;
type ValueFn = dyn Fn(&Value) -> String + Send + Sync;
type ValueInFn = dyn Fn(&str) -> Option<serde_json::Map<String, Value>> + Send + Sync;

/// THE ONE PARSER OF A CHAT, for its messages both ways: what the model wrote read into
/// parts ([`read`](Dialect::read)), what the model is to read written in its form
/// ([`write`](Dialect::write)). Everything outside this module works on our JSON and never
/// asks which dialect is active.
pub struct Dialect {
    /// The declared id (`json` for the default).
    pub id: &'static str,
    /// The call grammar it reads and writes.
    pub grammar: &'static Grammar,
    /// What one call is written as, in the words of a report.
    pub(crate) form: &'static str,
    /// Its text is what a row stores as it is written: a stored text needs no writing.
    pub(crate) rows_are_its_text: bool,
    /// How its calls hold values.
    pub(crate) holds: Holds,
    reader: Reader,
    calls: Box<CallsFn>,
    reply: Box<ReplyFn>,
    value: Box<ValueFn>,
    value_in: Box<ValueInFn>,
}

/// How a form holds the values of a call, and so which types it marks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Holds {
    /// The arguments are one JSON object: every type is marked.
    Json,
    /// Each argument is a text, an object among them its JSON: the types inside it are marked.
    Texts,
    /// A notation of the family's own: texts, lists, objects and null are marked.
    Notation,
    /// Elements in elements: null, lists and objects that hold something are marked.
    Elements,
}

/// How a dialect's calls stand in a text.
enum Reader {
    /// A JSON value of the text itself.
    Json,
    /// Blocks between marks of the dialect.
    Blocks(parts::Blocks),
}

/// What a call of our JSON form is called in a report.
const FORM_JSON: &str = include_str!("../model_format/res/texts/hint_form_json.txt");
/// What a call written as a block is called in a report.
const FORM_BLOCK: &str = include_str!("../model_format/res/texts/hint_form_block.txt");

/// The first JSON object of `text`.
fn object_in(text: &str) -> Option<serde_json::Map<String, Value>> {
    let at = text.find('{')?;
    match serde_json::Deserializer::from_str(&text[at..])
        .into_iter::<Value>()
        .next()
    {
        Some(Ok(Value::Object(m))) => Some(m),
        _ => None,
    }
}

/// Why a block no call came out of is not read.
fn unread() -> String {
    crate::model_format::fill(
        crate::model_format::texts::FAULT_BLOCKS,
        &[("read", "0"), ("blocks", "1")],
    )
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
        holds: Holds,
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
    ("xml", &[], Source::Custom(xml::xml_dialect)),
    (
        "qwen38",
        &["qwen3.8"],
        crate_src(
            Holds::Texts,
            "qwen_xml",
            include_str!("templates/qwen38.jinja"),
        ),
    ),
    (
        "qwen35",
        &["qwen3.5"],
        crate_src(
            Holds::Texts,
            "qwen_xml",
            include_str!("templates/qwen35.jinja"),
        ),
    ),
    (
        "qwen3coder",
        &["qwen3-coder"],
        crate_src(
            Holds::Texts,
            "qwen_xml",
            include_str!("templates/qwen3coder.jinja"),
        ),
    ),
    (
        "qwen3",
        &["qwen3-", "qwen3:"],
        crate_src(Holds::Json, "qwen", include_str!("templates/qwen3.jinja")),
    ),
    (
        "qwen25",
        &["qwen2.5"],
        crate_src(Holds::Json, "qwen", include_str!("templates/qwen25.jinja")),
    ),
    (
        "deepseek_v31",
        &["deepseek-v3.1"],
        crate_calls(
            Holds::Json,
            "deepseek31",
            include_str!("templates/deepseek_v31.jinja"),
            "deepseek",
        ),
    ),
    (
        "deepseek_v3",
        &["deepseek-v3"],
        crate_calls(
            Holds::Json,
            "deepseek",
            include_str!("templates/deepseek_v3.jinja"),
            "deepseek",
        ),
    ),
    (
        "glm47",
        &["glm-4.7"],
        crate_src(
            Holds::Texts,
            "glm47_moe",
            include_str!("templates/glm47.jinja"),
        ),
    ),
    (
        "glm46",
        &["glm-4.6"],
        crate_src(
            Holds::Texts,
            "glm45_moe",
            include_str!("templates/glm46.jinja"),
        ),
    ),
    (
        "glm45",
        &["glm-4.5"],
        crate_src(
            Holds::Texts,
            "glm45_moe",
            include_str!("templates/glm45.jinja"),
        ),
    ),
    (
        "kimi_k2",
        &["kimi-k2"],
        crate_calls(
            Holds::Json,
            "kimik2",
            include_str!("templates/kimi_k2.jinja"),
            "kimi_k2",
        ),
    ),
    (
        "minimax_m3",
        &["minimax-m3"],
        crate_calls(
            Holds::Elements,
            "minimax_m3",
            include_str!("templates/minimax_m3.jinja"),
            "minimax_m3",
        ),
    ),
    (
        "minimax_m2",
        &["minimax-m2"],
        crate_calls(
            Holds::Texts,
            "minimax_m2",
            include_str!("templates/minimax_m2.jinja"),
            "minimax",
        ),
    ),
    (
        "gemma4",
        &["gemma-4", "gemma4"],
        crate_src(
            Holds::Notation,
            "gemma4",
            include_str!("templates/gemma4.jinja"),
        ),
    ),
    (
        "inkling",
        &["inkling"],
        crate_src(
            Holds::Json,
            "inkling",
            include_str!("templates/inkling.jinja"),
        ),
    ),
    (
        "granite",
        &["granite-3", "granite-4"],
        crate_src(Holds::Json, "qwen", include_str!("templates/granite.jinja")),
    ),
    (
        "ergo",
        &["ergo-1", "/ergo"],
        Source::Custom(|g| framed::framed_dialect("ergo", g)),
    ),
];

const fn crate_src(holds: Holds, parser: &'static str, template: &'static str) -> Source {
    crate_calls(holds, parser, template, "")
}

const fn crate_calls(
    holds: Holds,
    parser: &'static str,
    template: &'static str,
    per_call: &'static str,
) -> Source {
    Source::Crate {
        parser,
        template,
        per_call,
        holds,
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
                    Source::Default => json::json_dialect(g),
                    Source::Crate {
                        parser,
                        template,
                        per_call,
                        holds,
                    } => model::model_dialect(
                        id,
                        *holds,
                        parser,
                        template,
                        per_call_marker(per_call),
                        g,
                    ),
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
    /// What `text` holds: its parts, in written order, covering it whole. `text` is what a
    /// model wrote, finished or still coming. Pure: the same text gives the same parts.
    #[must_use]
    pub fn read(&self, text: &str) -> Vec<Part> {
        match &self.reader {
            Reader::Json => parts::read_json(self.id, self.grammar, text),
            Reader::Blocks(form) => parts::read(self.id, self.grammar, form, text),
        }
    }

    /// `say` as the model reads it. Pure. A call set the form cannot write is a fault (no
    /// fallback to our form, owner 2026-12-03): every shipped dialect is tested to write
    /// every call shape.
    pub fn write(&self, say: Say<'_>) -> Result<String, String> {
        match say {
            Say::Text(text) => Ok(text.to_string()),
            Say::Calls(calls) => (self.calls)(calls),
            Say::Reply(value) => (self.reply)(value),
        }
    }

    /// A bare value, as the model is shown one to answer with.
    #[must_use]
    pub fn value(&self, v: &Value) -> String {
        (self.value)(v)
    }

    /// The object a text answers with: the named values it holds, as [`Self::value`] shows
    /// them, whatever stands around them.
    #[must_use]
    pub fn value_in(&self, text: &str) -> Option<serde_json::Map<String, Value>> {
        (self.value_in)(text)
    }

    /// `text` (prose and OUR calls, as stored) written for this model: every call of ours
    /// is the model's own call text, the prose byte for byte. A run of calls with only
    /// white space between them is written as one turn. Identity for the form rows are
    /// stored in.
    pub fn render_text(&self, text: &str) -> Result<String, String> {
        if self.rows_are_its_text {
            return self.write(Say::Text(text));
        }
        let mut out = String::with_capacity(text.len());
        for seg in split(self.grammar, text) {
            out.push_str(&match seg {
                Seg::Text(t) => self.write(Say::Text(t))?,
                Seg::Calls(calls, _) => self.write(Say::Calls(&calls))?,
            });
        }
        Ok(out)
    }

    /// Whether `text` holds a mark that opens one of its blocks.
    pub(crate) fn opens_in(&self, text: &str) -> bool {
        self.blocks()
            .is_some_and(|b| b.openers.iter().any(|o| text.contains(o)))
    }

    /// Its blocks, when its calls are written as blocks.
    fn blocks(&self) -> Option<&parts::Blocks> {
        match &self.reader {
            Reader::Json => None,
            Reader::Blocks(form) => Some(form),
        }
    }
}

/// What opens and closes a call block of every dialect, for tests.
#[cfg(test)]
pub(crate) fn markup_of(g: &Grammar) -> Vec<(&str, &str)> {
    native::native_blocks(g)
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
            holds,
        } => model::model_dialect(
            DIALECTS.iter().find(|(i, _, _)| *i == id).unwrap().0,
            *holds,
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
#[cfg(test)]
mod tests_answers;
