//! THE CALL GRAMMAR (#760): every tag, delimiter and name of the call form a model reads
//! and writes, as ONE object built from a resource file ([`SHIPPED`], `res/grammar.json`).
//!
//! The dialect layer ([`crate::dialect`]), the tag walk ([`crate::dialect::markup`]),
//! the call reader ([`crate::tool_parse::from_call`]), the thinking reader
//! ([`crate::think`]) and the checker ([`crate::call_check`]) take a `&Grammar` and build
//! from it; none of them holds a tag or delimiter literal.
//!
//! A [`Grammar`] maps the CODE's ids to the TEXT the model sees:
//! - `keys`: the call object's keys, by the ids in [`KEYS`];
//! - `tools`: the tool names, by the ids in [`crate::tool_parse::TOOLS`];
//! - `routing`: the routing names, by the ids in [`crate::tool_parse::ROUTING`];
//! - `think`: the markers a reasoning span is wrapped in;
//! - `xml`: the markup of our own form's XML twin;
//! - `headers`: the shapes of the row headers the kernel writes (`[reply to …]`,
//!   `[from …]`, `[fold …]`), written and read back by [`crate::route::header`].
//!
//! A [`crate::dialect::Call`] holds a call AS WRITTEN (the grammar's names);
//! [`crate::tool_parse::from_call::tool_call`] reads it into the router's
//! [`crate::tool_parse::ToolCall`], which holds the ids.
//!
//! [`Grammar::load`] refuses a set that cannot be read back unambiguously
//! ([`GrammarError`]).
//!
//! RECORD-AWARE (#709): a chat whose record leaves `line_summary` off reads its model's
//! answers in [`Grammar::offering`]`(false)`, the set without that tool: the name is no
//! tool there, so the not-a-tool refusal and the call checker do not name it. A stored
//! text is read in the whole set ([`Grammar::shipped`]), so a call kept in a history
//! still reads back.

use std::fmt;
use std::sync::OnceLock;

use regex::Regex;
use serde_json::{Map, Value};

use crate::tool_parse::{ROUTING, TOOLS};

/// The shipped set's resource file.
pub const SHIPPED: &str = include_str!("res/grammar.json");

/// The ids of the call object's keys: the tool's name, its arguments, and the one of a
/// `send`'s that says where it goes. The others are the payload: the verb and its arguments.
pub const KEYS: [&str; 3] = ["name", "arguments", "routing"];

/// The ids of the think markers.
pub const THINK: [&str; 2] = ["open", "close"];

/// The ids of the XML twin's markup, in the order a call is written.
pub const XML: [&str; 9] = [
    "call_open",
    "name_close",
    "call_close",
    "argument_open",
    "argument_close",
    "name_empty",
    "item_open",
    "item_close",
    "item_empty",
];

/// The ids of the row header shapes ([`crate::route::header`]): the three openers, the
/// separator and closing chars, and the words between a header's segments.
pub const HEADERS: [&str; 14] = [
    "reply", "from", "fold", "dot", "close", "up", "to", "msg", "re", "of", "batch", "left",
    "refs", "level",
];

/// The fields a call carries beside the grammar's names: the control tools' argument
/// names and the payload's verb key. A grammar name equal to one of them is refused.
pub const FIELDS: [&str; 6] = ["reason", "answer", "text", "summary", "of", "type"];

/// The XML markup searched for inside an argument's value text: the first char of each
/// is escaped in a value ([`Grammar::escape`]).
const IN_VALUES: [&str; 7] = [
    "call_open",
    "call_close",
    "argument_open",
    "argument_close",
    "item_open",
    "item_close",
    "item_empty",
];

/// The chars compact JSON writes outside a string: markup a value is searched for must
/// not start with one, or escaping could not reach it.
fn json_bare(c: char) -> bool {
    c.is_ascii_alphanumeric() || c.is_whitespace() || matches!(c, '"' | ':' | ',' | '-' | '+' | '.')
}

/// A char no markup may hold: an escape (`\`), a code mark (a backtick), a JSON
/// bracket, or a control char.
fn breaks(c: char) -> bool {
    c.is_control() || matches!(c, '\\' | '`' | '{' | '}' | '[' | ']')
}

/// A name as the grammar takes one: an identifier.
fn is_name(s: &str) -> bool {
    let mut cs = s.chars();
    cs.next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && cs.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Why a set is refused, naming the entries (`group.id`) at fault.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GrammarError {
    /// The file is no JSON object of the six groups.
    Shape(String),
    /// An entry is missing.
    Missing(String),
    /// An entry that must be one char is not.
    NotOneChar(String),
    /// An entry the grammar does not know.
    Unknown(String),
    /// An entry is not a string.
    NotText(String),
    /// An entry is empty.
    Empty(String),
    /// Two markup entries are the same text.
    Duplicate(String, String),
    /// One markup entry is a prefix of another.
    Prefix(String, String),
    /// An opener and its closer hold each other.
    Collide(String, String),
    /// An entry holds a char that breaks escaping.
    Escaping(String, char),
    /// Two names are the same text.
    SameName(String, String),
    /// A name clashes with a verb or a field.
    Clash(String, String),
}

impl fmt::Display for GrammarError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Shape(why) => {
                f.write_str(&crate::REFUSALS.render("grammar.shape", &[("why", why)]))
            }
            Self::Missing(e) => {
                f.write_str(&crate::REFUSALS.render("grammar.missing", &[("e", e)]))
            }
            Self::NotOneChar(e) => f.write_str(&crate::model_format::fill(
                crate::model_format::texts::GRAMMAR_NOT_ONE_CHAR,
                &[("e", e)],
            )),
            Self::Unknown(e) => {
                f.write_str(&crate::REFUSALS.render("grammar.unknown", &[("e", e)]))
            }
            Self::NotText(e) => {
                f.write_str(&crate::REFUSALS.render("grammar.not_text", &[("e", e)]))
            }
            Self::Empty(e) => f.write_str(&crate::REFUSALS.render("grammar.empty", &[("e", e)])),
            Self::Duplicate(a, b) => {
                f.write_str(&crate::REFUSALS.render("grammar.duplicate", &[("a", a), ("b", b)]))
            }
            Self::Prefix(a, b) => {
                f.write_str(&crate::REFUSALS.render("grammar.prefix", &[("a", a), ("b", b)]))
            }
            Self::Collide(a, b) => {
                f.write_str(&crate::REFUSALS.render("grammar.collide", &[("a", a), ("b", b)]))
            }
            Self::Escaping(e, c) => f.write_str(
                &crate::REFUSALS.render("grammar.escaping", &[("e", e), ("c", &format!("{c:?}"))]),
            ),
            Self::SameName(a, b) => {
                f.write_str(&crate::REFUSALS.render("grammar.same_name", &[("a", a), ("b", b)]))
            }
            Self::Clash(e, what) => {
                f.write_str(&crate::REFUSALS.render("grammar.clash", &[("e", e), ("what", what)]))
            }
        }
    }
}

impl std::error::Error for GrammarError {}

/// One loaded set: every tag, delimiter and name of the call form.
#[derive(Debug, Clone)]
pub struct Grammar {
    /// The think markers, in [`THINK`] order.
    think: [String; 2],
    /// The XML twin's markup, in [`XML`] order.
    xml: [String; 9],
    /// The call object's keys, in [`KEYS`] order.
    keys: [String; 3],
    /// The tool names, in [`TOOLS`] order.
    tools: [String; 6],
    /// Whether each tool is offered, in [`TOOLS`] order: an unoffered tool is spelled
    /// (its name stays taken) but is no tool when an answer is read ([`Self::without`]).
    offered: [bool; 6],
    /// The routing names, in [`ROUTING`] order.
    routing: [String; 8],
    /// The row header shapes, in [`HEADERS`] order.
    headers: [String; 14],
    /// The readers of the `[from …]` and `[reply to …]` headers, built from `headers`.
    shapes: crate::route::header::Shapes,
    /// `{"<name>": "…"` at the start of a text: the name a call gives first.
    named: Regex,
}

/// One group of the file, its entries in `ids` order.
fn group<const N: usize>(
    root: &Map<String, Value>,
    g: &str,
    ids: [&str; N],
) -> Result<[String; N], GrammarError> {
    let obj = root
        .get(g)
        .ok_or_else(|| GrammarError::Missing(g.to_string()))?;
    let obj = obj.as_object().ok_or_else(|| {
        GrammarError::Shape(crate::REFUSALS.render("grammar.not_object", &[("g", &g.to_string())]))
    })?;
    if let Some(k) = obj.keys().find(|k| !ids.contains(&k.as_str())) {
        return Err(GrammarError::Unknown(format!("{g}.{k}")));
    }
    let mut out: [String; N] = std::array::from_fn(|_| String::new());
    for (slot, id) in out.iter_mut().zip(ids) {
        let entry = format!("{g}.{id}");
        let v = obj
            .get(id)
            .ok_or_else(|| GrammarError::Missing(entry.clone()))?;
        let s = v
            .as_str()
            .ok_or_else(|| GrammarError::NotText(entry.clone()))?;
        if s.is_empty() {
            return Err(GrammarError::Empty(entry));
        }
        *slot = s.to_string();
    }
    Ok(out)
}

impl Grammar {
    /// The set in `text` (a resource file), validated: a set that cannot be read back
    /// unambiguously is refused.
    ///
    /// # Errors
    /// [`GrammarError`], naming the entries at fault.
    pub fn load(text: &str) -> Result<Self, GrammarError> {
        let root: Value =
            serde_json::from_str(text).map_err(|e| GrammarError::Shape(e.to_string()))?;
        let root = root.as_object().ok_or_else(|| {
            GrammarError::Shape(crate::REFUSALS.text("grammar.file_not_object").to_string())
        })?;
        const GROUPS: [&str; 6] = ["think", "xml", "keys", "tools", "routing", "headers"];
        if let Some(k) = root.keys().find(|k| !GROUPS.contains(&k.as_str())) {
            return Err(GrammarError::Unknown(k.clone()));
        }
        let think = group(root, "think", THINK)?;
        let xml = group(root, "xml", XML)?;
        let keys = group(root, "keys", KEYS)?;
        let tools = group(root, "tools", TOOLS)?;
        let routing = group(root, "routing", ROUTING)?;
        let headers = group(root, "headers", HEADERS)?;
        for id in ["dot", "close"] {
            let at = HEADERS.iter().position(|k| *k == id).expect("a header id");
            if headers[at].chars().count() != 1 {
                return Err(GrammarError::NotOneChar(format!("headers.{id}")));
            }
        }
        let shapes = crate::route::header::Shapes::build(&headers);
        let named = Regex::new(&format!(
            r#"^\{{\s*"{}"\s*:\s*"([^"\\]*)""#,
            regex::escape(&keys[0])
        ))
        .map_err(|e| GrammarError::Shape(e.to_string()))?;
        let g = Self {
            think,
            xml,
            keys,
            tools,
            offered: [true; 6],
            routing,
            headers,
            shapes,
            named,
        };
        g.check_markup()?;
        g.check_names()?;
        Ok(g)
    }

    /// The shipped set ([`SHIPPED`]), loaded once.
    ///
    /// # Panics
    /// The shipped file is refused; its test loads it.
    pub fn shipped() -> &'static Self {
        static G: OnceLock<Grammar> = OnceLock::new();
        G.get_or_init(|| {
            Self::load(SHIPPED).unwrap_or_else(|e| panic!("the shipped call grammar: {e}"))
        })
    }

    /// The shipped set as a chat reads its model's answers: every tool, or, for a chat
    /// whose record leaves the `line_summary` call off, the set without it (#709).
    #[must_use]
    pub fn offering(line_summary: bool) -> &'static Self {
        static OFF: OnceLock<Grammar> = OnceLock::new();
        if line_summary {
            Self::shipped()
        } else {
            OFF.get_or_init(|| Self::shipped().without(crate::line_summary::CALL))
        }
    }

    /// This set with the tool `id` not offered: its name is no tool when an answer is
    /// read ([`Self::tool_id`], [`Self::tools`]); it is still spelled ([`Self::tool`]).
    ///
    /// # Panics
    /// `id` is not in [`TOOLS`]: ids are code facts.
    #[must_use]
    pub fn without(&self, id: &str) -> Self {
        let mut g = self.clone();
        g.offered[TOOLS
            .iter()
            .position(|k| *k == id)
            .unwrap_or_else(|| panic!("`{id}` is not a tool id"))] = false;
        g
    }

    /// Whether the tool `id` is offered in this set.
    ///
    /// # Panics
    /// `id` is not in [`TOOLS`]: ids are code facts.
    #[must_use]
    pub fn offers(&self, id: &str) -> bool {
        self.offered[TOOLS
            .iter()
            .position(|k| *k == id)
            .unwrap_or_else(|| panic!("`{id}` is not a tool id"))]
    }

    /// Every markup entry, `(group.id, text)`.
    fn markup(&self) -> Vec<(String, &str)> {
        THINK
            .iter()
            .zip(&self.think)
            .map(|(id, t)| (format!("think.{id}"), t.as_str()))
            .chain(
                XML.iter()
                    .zip(&self.xml)
                    .map(|(id, t)| (format!("xml.{id}"), t.as_str())),
            )
            .collect()
    }

    /// Every name entry, `(group.id, text)`.
    fn names(&self) -> Vec<(String, &str)> {
        [
            ("keys", &KEYS[..], &self.keys[..]),
            ("tools", &TOOLS[..], &self.tools[..]),
            ("routing", &ROUTING[..], &self.routing[..]),
        ]
        .into_iter()
        .flat_map(|(g, ids, vals)| {
            ids.iter()
                .zip(vals)
                .map(move |(id, v)| (format!("{g}.{id}"), v.as_str()))
        })
        .collect()
    }

    fn check_markup(&self) -> Result<(), GrammarError> {
        let all = self.markup();
        for (e, t) in &all {
            if let Some(c) = t.chars().find(|c| breaks(*c)) {
                return Err(GrammarError::Escaping(e.clone(), c));
            }
            let first = t.chars().next().expect("checked non-empty");
            let in_values = IN_VALUES.iter().any(|id| *e == format!("xml.{id}"));
            if (in_values || e.starts_with("think.")) && json_bare(first) {
                return Err(GrammarError::Escaping(e.clone(), first));
            }
            // the end of a name: a char no name holds
            if (e == "xml.name_close" || e == "xml.name_empty") && (first.is_ascii_alphanumeric() || first == '_') {
                return Err(GrammarError::Escaping(e.clone(), first));
            }
        }
        for (open, close) in [
            ("think.open", "think.close"),
            ("xml.call_open", "xml.call_close"),
            ("xml.argument_open", "xml.argument_close"),
            ("xml.item_open", "xml.item_close"),
        ] {
            let text = |id: &str| all.iter().find(|(e, _)| e == id).map_or("", |(_, t)| *t);
            let (o, c) = (text(open), text(close));
            if o.contains(c) || c.contains(o) {
                return Err(GrammarError::Collide(open.to_string(), close.to_string()));
            }
        }
        for (i, (a, ta)) in all.iter().enumerate() {
            for (b, tb) in &all[i + 1..] {
                if ta == tb {
                    return Err(GrammarError::Duplicate(a.clone(), b.clone()));
                }
                if tb.starts_with(ta) {
                    return Err(GrammarError::Prefix(a.clone(), b.clone()));
                }
                if ta.starts_with(tb) {
                    return Err(GrammarError::Prefix(b.clone(), a.clone()));
                }
            }
        }
        Ok(())
    }

    fn check_names(&self) -> Result<(), GrammarError> {
        let all = self.names();
        for (e, t) in &all {
            if let Some(c) = t
                .chars()
                .find(|c| !(c.is_ascii_alphanumeric() || *c == '_'))
            {
                return Err(GrammarError::Escaping(e.clone(), c));
            }
            // a name opens with a letter or `_`
            if !is_name(t) {
                return Err(GrammarError::Escaping(
                    e.clone(),
                    t.chars().next().expect("checked non-empty"),
                ));
            }
        }
        for (i, (a, ta)) in all.iter().enumerate() {
            if let Some((b, _)) = all[i + 1..].iter().find(|(_, tb)| tb == ta) {
                return Err(GrammarError::SameName(a.clone(), b.clone()));
            }
        }
        for (e, t) in &all {
            if FIELDS.contains(t) {
                return Err(GrammarError::Clash(e.clone(), format!("field `{t}`")));
            }
            if fantastic_kernel::declared::kernel_verbs()
                .iter()
                .any(|v| v.name == *t)
            {
                return Err(GrammarError::Clash(e.clone(), format!("verb `{t}`")));
            }
        }
        Ok(())
    }

    /// The marker a reasoning span opens with.
    #[must_use]
    pub fn think_open(&self) -> &str {
        &self.think[0]
    }

    /// The marker a reasoning span closes with.
    #[must_use]
    pub fn think_close(&self) -> &str {
        &self.think[1]
    }

    /// What opens an XML call, before its name.
    #[must_use]
    pub fn call_open(&self) -> &str {
        &self.xml[0]
    }

    /// What ends a name in the XML twin's openers.
    #[must_use]
    pub fn name_close(&self) -> &str {
        &self.xml[1]
    }

    /// What closes an XML call.
    #[must_use]
    pub fn call_close(&self) -> &str {
        &self.xml[2]
    }

    /// What opens one argument of an XML call, before its key.
    #[must_use]
    pub fn argument_open(&self) -> &str {
        &self.xml[3]
    }

    /// What closes one argument of an XML call.
    #[must_use]
    pub fn argument_close(&self) -> &str {
        &self.xml[4]
    }

    /// What ends a name in the opener of an element that holds nothing.
    #[must_use]
    pub fn name_empty(&self) -> &str {
        &self.xml[5]
    }

    /// What opens one member of a list.
    #[must_use]
    pub fn item_open(&self) -> &str {
        &self.xml[6]
    }

    /// What closes one member of a list.
    #[must_use]
    pub fn item_close(&self) -> &str {
        &self.xml[7]
    }

    /// A member of a list that holds nothing.
    #[must_use]
    pub fn item_empty(&self) -> &str {
        &self.xml[8]
    }

    /// The tags a value's text may not hold as they are.
    #[must_use]
    pub fn reserved(&self) -> [&str; 7] {
        [0, 2, 3, 4, 6, 7, 8].map(|i| self.xml[i].as_str())
    }

    /// The call object's key for `id`, one of [`KEYS`].
    ///
    /// # Panics
    /// `id` is not in [`KEYS`]: ids are code facts.
    #[must_use]
    pub fn key(&self, id: &str) -> &str {
        &self.keys[KEYS
            .iter()
            .position(|k| *k == id)
            .unwrap_or_else(|| panic!("`{id}` is not a call key id"))]
    }

    /// The tool name for `id`, one of [`TOOLS`].
    ///
    /// # Panics
    /// `id` is not in [`TOOLS`]: ids are code facts.
    #[must_use]
    pub fn tool(&self, id: &str) -> &str {
        &self.tools[TOOLS
            .iter()
            .position(|k| *k == id)
            .unwrap_or_else(|| panic!("`{id}` is not a tool id"))]
    }

    /// The id of the tool written `name`; `None` for a name that is no tool, or names
    /// a tool this set does not offer.
    #[must_use]
    pub fn tool_id(&self, name: &str) -> Option<&'static str> {
        self.tools
            .iter()
            .position(|t| t == name)
            .filter(|i| self.offered[*i])
            .map(|i| TOOLS[i])
    }

    /// Every offered tool name, in [`TOOLS`] order.
    #[must_use]
    pub fn tools(&self) -> Vec<&str> {
        self.tools
            .iter()
            .zip(self.offered)
            .filter(|(_, on)| *on)
            .map(|(t, _)| t.as_str())
            .collect()
    }

    /// The routing name for `id`, one of [`ROUTING`].
    ///
    /// # Panics
    /// `id` is not in [`ROUTING`]: ids are code facts.
    #[must_use]
    pub fn route(&self, id: &str) -> &str {
        &self.routing[ROUTING
            .iter()
            .position(|k| *k == id)
            .unwrap_or_else(|| panic!("`{id}` is not a routing id"))]
    }

    /// The id of the routing name written `name`; `None` for a name that is no routing name.
    #[must_use]
    pub fn route_id(&self, name: &str) -> Option<&'static str> {
        self.routing
            .iter()
            .position(|t| t == name)
            .map(|i| ROUTING[i])
    }

    /// Every routing name, in [`ROUTING`] order.
    #[must_use]
    pub fn routes(&self) -> &[String] {
        &self.routing
    }

    /// The row header text for `id`, one of [`HEADERS`].
    ///
    /// # Panics
    /// `id` is not in [`HEADERS`]: ids are code facts.
    #[must_use]
    pub fn header(&self, id: &str) -> &str {
        &self.headers[HEADERS
            .iter()
            .position(|k| *k == id)
            .unwrap_or_else(|| panic!("`{id}` is not a header id"))]
    }

    /// The readers of this set's row headers.
    pub(crate) fn shapes(&self) -> &crate::route::header::Shapes {
        &self.shapes
    }

    /// The name a JSON value starting at `json` gives first, under the name key.
    #[must_use]
    pub fn named<'t>(&self, json: &'t str) -> Option<&'t str> {
        self.named
            .captures(json)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str())
    }

    /// `json` (compact JSON text) with `<`, `>` and `&`, and the first char of every XML
    /// markup entry a value is searched for, written as JSON escapes: lossless, and no
    /// value holds markup of this set or a tag a native format reads. The load check makes
    /// each such char one compact JSON writes only inside strings.
    #[must_use]
    pub fn escape(&self, json: &str) -> String {
        let mut chars: Vec<char> = vec!['<', '>', '&'];
        for id in IN_VALUES {
            let first = self.xml[XML.iter().position(|x| *x == id).expect("an XML id")]
                .chars()
                .next()
                .expect("checked non-empty");
            if !chars.contains(&first) {
                chars.push(first);
            }
        }
        let mut out = String::with_capacity(json.len());
        for c in json.chars() {
            if chars.contains(&c) {
                let mut buf = [0u16; 2];
                for u in c.encode_utf16(&mut buf) {
                    out.push_str(&format!("\\u{u:04x}"));
                }
            } else {
                out.push(c);
            }
        }
        out
    }
}

/// The test sets and their helpers, for the parser and checker suites.
#[cfg(test)]
#[path = "tests_grammar_sets.rs"]
pub(crate) mod sets;

#[cfg(test)]
#[path = "tests_grammar.rs"]
mod tests;
