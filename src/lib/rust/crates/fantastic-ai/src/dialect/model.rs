//! The MODEL dialects: a model family's own call form. The `tool-parser` crate reads a
//! block of it; the family's own chat template (bundled under `templates/`, rendered with
//! minijinja) writes calls.

use super::native::{held, hermes_open, native_blocks, quote, tags, thought_tags};
use super::notation::{nulls_only, Notation};
use super::parts::{Blocks, What};
use super::{xml, Call, Dialect, Holds, Reader, FORM_BLOCK};
use crate::grammar::Grammar;
use crate::tool_parse::from_call::payload_of;
use fantastic_kernel::typing::object_from_text;
use futures_util::FutureExt;
use minijinja::{context, Environment, Error, ErrorKind};
use serde_json::{json, Map, Value};
use std::sync::{Arc, LazyLock};
use tool_parser::ParserFactory;

/// The arguments of a `send` that are objects where the arguments are texts: where it goes,
/// and what stands beside that ([`held`]).
pub(super) fn objects(g: &Grammar) -> [&str; 2] {
    [g.key("routing"), held()]
}

/// `c` as a form whose arguments are texts writes it: what stands beside a `send`'s routing
/// held in one object.
fn hold(g: &Grammar, c: &Call) -> Call {
    let routing = c.arguments.get(g.key("routing"));
    let (Some(routing), Some(args)) = (routing, c.arguments.as_object()) else {
        return c.clone();
    };
    Call {
        name: c.name.clone(),
        arguments: json!({g.key("routing"): routing, held(): payload_of(g, args)}),
    }
}

/// The inverse of [`hold`]: the held object's members stand where it stood; none of them
/// replaces the call's own routing. A call written with its verb beside the routing is
/// taken as it is.
fn lay_out(c: Call) -> Call {
    let Value::Object(args) = c.arguments else {
        return c;
    };
    if args.contains_key("type") {
        return Call {
            name: c.name,
            arguments: Value::Object(args),
        };
    }
    let mut out = Map::new();
    for (k, v) in args {
        match v {
            Value::Object(members) if k == held() => {
                for (k, v) in members {
                    out.entry(k).or_insert(v);
                }
            }
            // an empty object, in a form that marks no types
            Value::String(s) if k == held() && s.is_empty() => {}
            v => {
                out.insert(k, v);
            }
        }
    }
    Call {
        name: c.name,
        arguments: Value::Object(out),
    }
}

/// `text` as a JSON string, its markup escaped.
fn literal(g: &Grammar, text: &str) -> String {
    g.escape(&Value::from(text).to_string())
}

/// Whether the family's parser gives `text`, written as it is, back as it is: it holds none
/// of the form's `tags` and no entity, no white space at its ends, and does not read as a
/// JSON string itself, nor where its type is not declared as an object or a list.
fn plain(tags: &[String], declared: bool, text: &str) -> bool {
    const ENTITIES: [&str; 5] = ["&lt;", "&gt;", "&amp;", "&quot;", "&apos;"];
    text.trim() == text
        && !text.starts_with('"')
        && (declared || !text.starts_with(['{', '[']))
        && !tags.iter().any(|t| text.contains(t.as_str()))
        && !ENTITIES.iter().any(|e| text.contains(e))
}

/// A JSON value as a template value. Built by hand: serde's arbitrary-precision numbers
/// would reach a template as a map (`{"$serde_json::private::Number": "13"}`).
pub(super) fn mj(v: &Value) -> minijinja::Value {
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

/// The tools as the family's parser is told them: every tool of the grammar `g`, and those
/// `read` names, with the arguments `props` gives for each.
fn tools(
    g: &Grammar,
    read: &[Call],
    props: impl Fn(&Map<String, Value>) -> Value,
) -> Vec<openai_protocol::common::Tool> {
    let none = Map::new();
    let mut names: Vec<&str> = g.tools().into_iter().collect();
    for c in read {
        if !names.contains(&c.name.as_str()) {
            names.push(&c.name);
        }
    }
    names
        .into_iter()
        .map(|n| {
            // the arguments of every call of it in the block
            let mut args = none.clone();
            for c in read.iter().filter(|c| c.name == n) {
                for (k, v) in c.arguments.as_object().unwrap_or(&none) {
                    args.insert(k.clone(), v.clone());
                }
            }
            serde_json::from_value(json!({"type": "function", "function": {"name": n, "parameters": {"type": "object", "properties": props(&args)}}})).expect("a tool schema")
        })
        .collect()
}

/// The declared texts of the control tools: `reason`, `answer`, `text`, `summary`, and `of`,
/// the row a `keep` names. A `42` or a `{"a":1}` in one is that text.
fn is_text(k: &str) -> bool {
    crate::grammar::FIELDS[..5].contains(&k)
}

/// The types of a form whose arguments are texts, `args` being what a block holds: the
/// objects of a `send`, else a text, which the agent called reads by its own declaration.
fn text_types(g: &Grammar, args: &Map<String, Value>) -> Value {
    let mut props = Map::new();
    for k in args.keys() {
        props.insert(k.clone(), json!({"type": "string"}));
    }
    for k in objects(g) {
        props.insert(k.to_string(), json!({"type": "object"}));
    }
    for k in &crate::grammar::FIELDS[..5] {
        props.insert((*k).to_string(), json!({"type": "string"}));
    }
    Value::Object(props)
}

/// What starts and ends the stand-in of a value in a rendered text.
const HOLE: char = '\u{2063}';

/// The stand-in the argument `j` of the call `i` carries through the template.
fn hole(i: usize, j: usize) -> String {
    format!("{HOLE}ARGS{i}.{j}{HOLE}")
}

/// The ways a template writes a stand-in, the longest first, and the value that takes its place.
struct Filling {
    ways: Vec<String>,
    value: String,
}

/// `text` with every stand-in replaced by its value; a value is never looked into.
fn fill_holes(text: &str, fillings: &Fillings) -> String {
    let mut out = String::with_capacity(text.len());
    let mut from = 0usize;
    let mut seek = 0usize;
    while let Some(at) = text[seek..].find(HOLE).map(|o| seek + o) {
        let body = at + HOLE.len_utf8();
        let Some(end) = text[body..].find(HOLE).map(|o| body + o + HOLE.len_utf8()) else {
            break;
        };
        let Some(f) = fillings.get(&text[at..end]) else {
            seek = body;
            continue;
        };
        let (start, stop) = f
            .ways
            .iter()
            .find_map(|w| {
                let start = at.checked_sub(w.find(HOLE)?)?;
                (start >= from && text.get(start..)?.starts_with(w.as_str()))
                    .then(|| (start, start + w.len()))
            })
            .unwrap_or((at, end));
        out.push_str(&text[from..start]);
        out.push_str(&f.value);
        from = stop;
        seek = stop;
    }
    out.push_str(&text[from..]);
    out
}

/// The tags of a form in what its template wrote around `text`'s values.
fn tags_in(text: &str) -> Vec<String> {
    static TAG: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r#"<[^<>\s="]+(?:[>=]|\s+name=")"#).expect("a pattern"));
    let mut out: Vec<String> = Vec::new();
    for t in TAG.find_iter(text).map(|m| m.as_str().to_string()) {
        if !out.contains(&t) {
            out.push(t);
        }
    }
    out
}

/// `json` with the first char of each of `tags` in it as a JSON escape: a tag starts with no
/// char compact JSON writes outside a string.
pub(super) fn escape_tags(json: &str, tags: &[String]) -> String {
    let mut out = String::with_capacity(json.len());
    let mut from = 0usize;
    for (i, c) in json.char_indices() {
        if c == '<' && tags.iter().any(|t| json[i..].starts_with(t.as_str())) {
            out.push_str(&json[from..i]);
            out.push_str("\\u003c");
            from = i + 1;
        }
    }
    out.push_str(&json[from..]);
    out
}

pub(super) fn env_for(template: &'static str) -> Environment<'static> {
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

/// The text a template is given where its place in a turn is looked for.
const MARK: &str = "\u{2063}MARK\u{2063}";

/// A turn of a template: what stands before the calls and after them. A template only
/// appends, so `[user]` written alone is a prefix of `[user, assistant]`; a plain answer
/// written after it gives the assistant turn's header and end. Any template that breaks this
/// is a fault of the dialect, never a stand-in.
struct Turn {
    /// The user turn before it.
    lead: String,
    /// What the assistant turn opens and ends with.
    head: String,
    end: String,
    /// What the generation prompt adds after the user turn: the part of a turn the model does
    /// not write itself (`<|message_model|>`), when the prompt extends the user turn.
    gen_head: Option<String>,
}

/// What a template writes around the value a call was answered with.
#[derive(Clone)]
struct Frame {
    open: String,
    close: String,
}

/// The calls rendered so far, bounded by bytes (a call set may hold a whole file).
#[derive(Default)]
struct Cache {
    texts: std::collections::HashMap<String, String>,
    bytes: usize,
}

const CACHE_BYTES: usize = 32 << 20;

/// HOW A FAMILY'S TEMPLATE WRITES: it is given stand-ins, never the values. It writes its
/// form around them, and each is replaced by its value as the form holds it, so no template
/// can change a value.
struct Form {
    id: &'static str,
    holds: Holds,
    g: &'static Grammar,
    env: Environment<'static>,
    tools: Value,
    notation: Option<Notation>,
    elements: Option<xml::Tags<'static>>,
    turn: Result<Turn, String>,
    /// The tags of its calls, and those of its replies with them.
    call_tags: Vec<String>,
    reply_tags: Vec<String>,
    /// Around an object, and around any other value.
    frames: [Result<Frame, String>; 2],
    cache: std::sync::Mutex<Cache>,
}

impl Form {
    fn new(
        id: &'static str,
        holds: Holds,
        template: &'static str,
        marks: &[(&'static str, &'static str)],
        g: &'static Grammar,
    ) -> Self {
        let own: Vec<String> = marks
            .iter()
            .flat_map(|(o, c)| [(*o).to_string(), (*c).to_string()])
            .collect();
        let mut form = Self {
            id,
            holds,
            g,
            env: env_for(template),
            tools: json!(tools(g, &[], |a| text_types(g, a))),
            notation: (holds == Holds::Notation).then(|| {
                let quote = quote(id);
                Notation {
                    quote,
                    tags: own.iter().cloned().chain([quote.to_string()]).collect(),
                }
            }),
            elements: (holds == Holds::Elements).then(|| tags(id, g)),
            turn: Err(String::new()),
            call_tags: Vec::new(),
            reply_tags: Vec::new(),
            frames: [Err(String::new()), Err(String::new())],
            cache: std::sync::Mutex::default(),
        };
        form.turn = form.find_turn();
        // the tags are read off a call it writes
        let sample = Call {
            name: g.tool("send").to_string(),
            arguments: json!({g.key("routing"): {}}),
        };
        let written = form
            .write(std::slice::from_ref(&sample))
            .unwrap_or_default();
        form.call_tags = tags_in(&written);
        form.call_tags
            .extend(own.into_iter().filter(|t| !written.contains(t.as_str())));
        form.frames = [form.find_frame(true), form.find_frame(false)];
        form.reply_tags = form.call_tags.clone();
        for f in form.frames.iter().flatten() {
            form.reply_tags.extend(tags_in(&f.open));
            form.reply_tags.extend(tags_in(&f.close));
        }
        if let Some(t) = &form.elements {
            form.reply_tags
                .extend(t.reserved.iter().map(|t| (*t).to_string()));
        }
        form.cache = std::sync::Mutex::default();
        form
    }

    fn go(&self, msgs: Value, gen: bool) -> Result<String, Error> {
        self.env.get_template("chat")?.render(
            context! { messages => mj(&msgs), tools => mj(&self.tools), add_generation_prompt => gen },
        )
    }

    fn refusal(&self, id: &str) -> String {
        crate::REFUSALS.render(id, &[("id", &self.id.to_string())])
    }

    fn user() -> Value {
        json!({"role": "user", "content": "go"})
    }

    fn find_turn(&self) -> Result<Turn, String> {
        let refused = |what: &str, e: Error| {
            crate::REFUSALS.render(what, &[("id", &self.id.to_string()), ("e", &e.to_string())])
        };
        let lead = self
            .go(json!([Self::user()]), false)
            .map_err(|e| refused("dialect.user_turn", e))?;
        let gen = self
            .go(json!([Self::user()]), true)
            .map_err(|e| refused("dialect.gen_prompt", e))?;
        // empty: the model writes the whole turn itself (Inkling)
        let gen_head = gen.strip_prefix(lead.as_str()).map(str::to_string);
        let plain = self
            .go(
                json!([Self::user(), {"role": "assistant", "content": MARK}]),
                false,
            )
            .map_err(|e| refused("dialect.plain_answer", e))?;
        let turn = plain
            .strip_prefix(lead.as_str())
            .ok_or_else(|| self.refusal("dialect.not_prefix_conv"))?;
        let (head, end) = turn
            .split_once(MARK)
            .ok_or_else(|| self.refusal("dialect.plain_loses"))?;
        let (head, end) = (head.to_string(), end.to_string());
        Ok(Turn {
            lead,
            head,
            end,
            gen_head,
        })
    }

    /// The assistant turn holding `calls` (a name and the arguments the template is given),
    /// and `after` it, in the first of the shapes the template takes: templates differ in
    /// whether they want the arguments as text and an empty answer beside the calls.
    fn render(&self, calls: &[(String, Value)], after: &[Value], holds: &str) -> Option<String> {
        const SHAPES: [(bool, &str); 4] = [(false, ""), (true, ""), (false, " "), (true, " ")];
        SHAPES.iter().find_map(|(as_str, content)| {
            let calls: Vec<Value> = calls
                .iter()
                .enumerate()
                .map(|(i, (name, a))| {
                    let a = if *as_str {
                        json!(a.to_string())
                    } else {
                        a.clone()
                    };
                    json!({"id": format!("functions.{name}:{i}"), "type": "function", "function": {"name": name, "arguments": a}})
                })
                .collect();
            let mut msgs = vec![
                Self::user(),
                json!({"role": "assistant", "content": content, "tool_calls": calls}),
            ];
            msgs.extend(after.iter().cloned());
            self.go(Value::Array(msgs), false)
                .ok()
                .filter(|s| s.contains(holds))
        })
    }

    /// The argument `k` as the form holds it.
    fn argument(&self, k: &str, v: &Value) -> String {
        if let Some(n) = &self.notation {
            return n.write(v);
        }
        if let Some(t) = &self.elements {
            return xml::inner(t, v);
        }
        match v {
            Value::String(s)
                if !objects(self.g).contains(&k) && plain(&self.call_tags, is_text(k), s) =>
            {
                s.clone()
            }
            Value::String(s) => literal(self.g, s),
            other => self.g.escape(&other.to_string()),
        }
    }

    /// The arguments of the call `i` as the template is given them: a stand-in for all of
    /// them (`whole`: as an object, for a template that takes no text) or for each.
    fn stand_ins(
        &self,
        i: usize,
        args: &Map<String, Value>,
        whole: bool,
        fill: &mut Fillings,
    ) -> Value {
        if self.holds == Holds::Json {
            let h = hole(i, 0);
            let value = self.g.escape(&Value::Object(args.clone()).to_string());
            let quoted = Value::from(h.as_str()).to_string();
            let (given, ways) = if whole {
                (
                    json!({h.as_str(): h}),
                    vec![
                        format!("{{{quoted}:{quoted}}}"),
                        format!("{{{quoted}: {quoted}}}"),
                    ],
                )
            } else {
                (json!(h), vec![quoted, h.clone()])
            };
            fill.insert(h, Filling { ways, value });
            return given;
        }
        let mut given = Map::new();
        for (j, (k, v)) in args.iter().enumerate() {
            let h = hole(i, j);
            let ways = match &self.notation {
                Some(n) => vec![format!("{0}{h}{0}", n.quote)],
                None => vec![h.clone()],
            };
            let value = self.argument(k, v);
            fill.insert(h.clone(), Filling { ways, value });
            let name = match self.holds {
                Holds::Notation => Notation::name(k),
                _ => match &self.elements {
                    Some(t) => xml::key_out(t, k),
                    None => xml::name_out(k),
                },
            };
            given.insert(name, json!(h));
        }
        Value::Object(given)
    }

    /// The text of `calls`: one turn.
    fn write(&self, calls: &[Call]) -> Result<String, String> {
        let turn = self.turn.as_ref().map_err(Clone::clone)?;
        let key = serde_json::to_string(
            &calls
                .iter()
                .map(|c| (&c.name, &c.arguments))
                .collect::<Vec<_>>(),
        )
        .expect("calls serialize");
        if let Some(hit) = self.cache.lock().expect("render cache").texts.get(&key) {
            return Ok(hit.clone());
        }
        let mut fill = Fillings::new();
        let mut full = None;
        for whole in [false, true] {
            fill.clear();
            let given = calls
                .iter()
                .enumerate()
                .map(|(i, c)| {
                    let c = match self.holds {
                        Holds::Texts => std::borrow::Cow::Owned(hold(self.g, c)),
                        _ => std::borrow::Cow::Borrowed(c),
                    };
                    let args = c.arguments.as_object().ok_or_else(|| {
                        crate::REFUSALS.text("dialect.args_not_object").to_string()
                    })?;
                    let name = match self.holds {
                        Holds::Json => c.name.clone(),
                        _ => xml::name_out(&c.name),
                    };
                    Ok((name, self.stand_ins(i, args, whole, &mut fill)))
                })
                .collect::<Result<Vec<_>, String>>()?;
            full = self.render(&given, &[], "");
            if full.is_some() || self.holds != Holds::Json {
                break;
            }
        }
        let full = full.ok_or_else(|| self.refusal("dialect.template_refuses"))?;
        // the calls' text: the turn past the user turn and the assistant header, before its end
        let text = full
            .strip_prefix(turn.lead.as_str())
            .ok_or_else(|| self.refusal("dialect.not_prefix_call"))?;
        // two exact rules: the plain turn's header, or (a template that writes the role token
        // on every part, Inkling) the part the generation prompt writes for the model
        let body = text
            .strip_prefix(turn.head.as_str())
            .or_else(|| {
                let gen = turn.gen_head.as_deref()?;
                text.strip_prefix(gen)
            })
            .ok_or_else(|| self.refusal("dialect.call_opens"))?;
        let body = body
            .strip_suffix(turn.end.as_str())
            .ok_or_else(|| self.refusal("dialect.call_ends"))?;
        // an empty thought the template writes before the calls (`<think></think>`) is no part of them
        let mut out = body.trim();
        for (open, close) in thought_tags() {
            out = out
                .strip_prefix(open)
                .and_then(|r| r.trim_start().strip_prefix(close))
                .map_or(out, str::trim_start);
        }
        let out = fill_holes(out, &fill);
        let size = key.len() + out.len();
        if size <= CACHE_BYTES / 4 {
            let mut c = self.cache.lock().expect("render cache");
            if c.bytes + size > CACHE_BYTES {
                *c = Cache::default();
            }
            c.bytes += size;
            c.texts.insert(key, out.clone());
        }
        Ok(out)
    }

    /// What the template writes around the answer to a call, read off two answers in a row:
    /// what stands between them that the end of the turn does not repeat opens one.
    fn find_frame(&self, object: bool) -> Result<Frame, String> {
        let refused = || self.refusal("dialect.reply_frame");
        let tool = self.g.tool("send").to_string();
        let (a, b) = (hole(0, 0), hole(0, 1));
        // how the template is given an answer, and writes it
        let given = |h: &str| {
            if object && self.notation.is_some() {
                json!({h: h})
            } else {
                json!(h)
            }
        };
        let way = |h: &str| match &self.notation {
            Some(n) if object => format!("{{{h}:{0}{h}{0}}}", n.quote),
            Some(n) => format!("{0}{h}{0}", n.quote),
            None => h.to_string(),
        };
        let id = format!("functions.{tool}:0");
        let listed = json!({"role": "tool", "content": "", "tool_responses": [
            {"name": tool, "response": given(&a)}, {"name": tool, "response": given(&b)}]});
        let turn =
            |h: &str| json!({"role": "tool", "name": tool, "tool_call_id": id, "content": h});
        let call = [(tool.clone(), json!({}))];
        let full = self
            .render(&call, &[listed], &b)
            .or_else(|| self.render(&call, &[turn(&a), turn(&b)], &b))
            .ok_or_else(refused)?;
        let (a, b) = (way(&a), way(&b));
        let (a_end, b_start) = (
            full.find(&a).ok_or_else(refused)? + a.len(),
            full.find(&b).ok_or_else(refused)?,
        );
        let between = full.get(a_end..b_start).ok_or_else(refused)?;
        let after = &full[b_start + b.len()..];
        let same: usize = between
            .chars()
            .zip(after.chars())
            .take_while(|(x, y)| x == y)
            .map(|(x, _)| x.len_utf8())
            .sum();
        // never inside a tag
        let shut = match (between[..same].rfind('<'), between[..same].rfind('>')) {
            (Some(o), c) if c.is_none_or(|c| c < o) => o,
            _ => same,
        };
        let (mut close, mut open) = (&between[..shut], &between[shut..]);
        // a turn's own header and end are no part of it, unless the turn is all it has
        let asked = self
            .go(json!([{"role": "user", "content": MARK}]), false)
            .map_err(|_| refused())?;
        let (head, end) = asked.split_once(MARK).ok_or_else(refused)?;
        let last = head
            .rfind('<')
            .map(|i| &head[i..])
            .filter(|t| t.ends_with('>'));
        if let Some(rest) = last.and_then(|t| open.rsplit_once(t)).map(|(_, r)| r) {
            if !rest.trim().is_empty() {
                open = rest;
                close = close.trim_end().strip_suffix(end.trim()).unwrap_or(close);
            }
        }
        Ok(Frame {
            open: open.trim_start().to_string(),
            close: close.trim_end().to_string(),
        })
    }

    /// The answer `v` to a call.
    fn reply(&self, v: &Value) -> Result<String, String> {
        let frame = self.frames[usize::from(!v.is_object())]
            .as_ref()
            .map_err(Clone::clone)?;
        let text = match (&self.notation, v) {
            (Some(n), v) => n.write(v),
            (None, Value::String(s)) if !self.reply_tags.iter().any(|t| s.contains(t.as_str())) => {
                s.clone()
            }
            (None, v) => escape_tags(&v.to_string(), &self.reply_tags),
        };
        Ok(format!("{}{text}{}", frame.open, frame.close))
    }

    /// A bare value.
    fn value(&self, v: &Value) -> String {
        match (&self.notation, &self.elements) {
            (Some(n), _) => n.write(v),
            (_, Some(t)) => xml::reply(t, v),
            _ => v.to_string(),
        }
    }
}

type Fillings = std::collections::HashMap<String, Filling>;

/// What opens and closes a block of the family the crate's `parser` reads: the marks it
/// takes, a mark that only holds another one left out.
fn marks_of(parser: &str, g: &'static Grammar) -> Vec<(&'static str, &'static str)> {
    let probe = ParserFactory::new().registry().create_parser(parser);
    let takes = |open: &str| probe.as_ref().is_some_and(|p| p.has_tool_markers(open));
    let all: Vec<(&'static str, &'static str)> = native_blocks(g)
        .into_iter()
        .filter(|(open, _)| takes(open))
        .collect();
    all.iter()
        .filter(|(open, _)| !all.iter().any(|(o, _)| o != open && open.contains(o)))
        .copied()
        .collect()
}

pub(super) fn model_dialect(
    id: &'static str,
    holds: Holds,
    parser: &'static str,
    template: &'static str,
    per_call: &'static str,
    g: &'static Grammar,
) -> Dialect {
    let marks = marks_of(parser, g);
    let openers: Vec<&'static str> = marks.iter().map(|(open, _)| *open).collect();
    // a closer of several blocks ends the message they stand in, not a call
    let mut closers: Vec<&'static str> = marks
        .iter()
        .map(|(_, close)| *close)
        .filter(|c| marks.iter().filter(|(_, o)| o == c).count() == 1)
        .collect();
    let form = Arc::new(Form::new(id, holds, template, &marks, g));
    closers.extend(form.elements.iter().flat_map(xml::Tags::closers));
    // what the template writes ahead of a call's opener, up to the tool's name: read off one
    // call it wrote (any tool's name serves: the name is cut off, the arguments are empty)
    let tool = g.tool("send");
    let one = form
        .write(&[Call {
            name: tool.to_string(),
            arguments: json!({}),
        }])
        .unwrap_or_default();
    let ahead = openers
        .iter()
        .filter_map(|o| one.find(o))
        .min()
        .and_then(|at| one[..at].strip_suffix(tool))
        .unwrap_or_default()
        .to_string();
    let family = Arc::new(Family {
        g,
        parser,
        form: Arc::clone(&form),
        marks,
        per_call,
        factory: ParserFactory::new(),
    });
    let (calls, reply, value) = (Arc::clone(&form), Arc::clone(&form), form);
    let block = Arc::clone(&family);
    Dialect {
        id,
        grammar: g,
        form: FORM_BLOCK,
        rows_are_its_text: false,
        holds,
        reader: Reader::Blocks(Blocks {
            openers,
            closers,
            ahead,
            block: Box::new(move |text| block.block(text)),
        }),
        calls: Box::new(move |c| calls.write(c)),
        reply: Box::new(move |v| reply.reply(v)),
        value: Box::new(move |v| value.value(v)),
        value_in: Box::new(move |text| family.value_in(text)),
    }
}

/// How a family's call block is read: by the crate's parser, one block at a time.
struct Family {
    g: &'static Grammar,
    parser: &'static str,
    form: Arc<Form>,
    /// What opens a block of it, and closes it.
    marks: Vec<(&'static str, &'static str)>,
    /// What opens each call of a block that holds several (empty: the block is read whole).
    per_call: &'static str,
    factory: ParserFactory,
}

impl Family {
    /// The block `text` opens with, in its pieces: the calls of a section one by one, any
    /// other block whole. With no closer it ends where the next block opens, else at the
    /// end of the call it holds (a form whose block ends with its message), else it is open.
    fn block(&self, text: &str) -> Vec<(usize, What)> {
        let (open, close) = *self
            .marks
            .iter()
            .filter(|(open, _)| text.starts_with(open))
            .max_by_key(|(open, _)| open.len())
            .expect("the text opens with a mark of the family");
        let body = open.len();
        let shut = text[body..].find(close).map(|c| body + c);
        let next = self
            .marks
            .iter()
            .filter_map(|(o, _)| text[body..].find(o).map(|n| body + n))
            .min();
        // where the block's text ends, and the byte past it
        let (last, end, over) = match (shut, next) {
            (Some(c), _) => (c, c + close.len(), true),
            (None, Some(n)) => (n, n, true),
            (None, None) => (text.len(), text.len(), false),
        };
        let mut from: Vec<usize> = if self.per_call.is_empty() {
            Vec::new()
        } else {
            text[body..last]
                .match_indices(self.per_call)
                .map(|(i, _)| body + i)
                .collect()
        };
        if from.is_empty() {
            let one = &text[..end];
            return vec![match self.calls(one) {
                Ok(calls) if over => (end, What::Calls(calls)),
                Ok(calls) => (message_end(one, body), What::Calls(calls)),
                Err(why) if over => (end, What::Fault(why, self.meant(one))),
                Err(why) => (end, What::Open(why, Vec::new())),
            }];
        }
        from[0] = body;
        let ends: Vec<usize> = from[1..].iter().copied().chain([last]).collect();
        let pieces = from.len();
        from.into_iter()
            .zip(ends)
            .enumerate()
            .map(|(i, (start, stop))| {
                let last_one = i + 1 == pieces;
                let at = if last_one { end } else { stop };
                if let Some(t) = &self.form.elements {
                    return (at, element_call(t, &text[start..stop], last_one && !over));
                }
                let what = match self.calls(&format!("{open}{}{close}", &text[start..stop])) {
                    Ok(calls) => What::Calls(calls),
                    Err(why) if last_one && !over => What::Open(why, Vec::new()),
                    Err(why) => What::Fault(why, Vec::new()),
                };
                (at, what)
            })
            .collect()
    }

    /// The calls of our JSON form a block that does not read holds: what it was meant as.
    fn meant(&self, block: &str) -> Vec<Call> {
        super::scan(self.g, block)
            .into_iter()
            .filter_map(|f| match f.body {
                super::Body::Call(c) => Some(c),
                _ => None,
            })
            .collect()
    }

    /// The calls of one block, or why it holds none that reads: a parser leaves a block it
    /// cannot read as text, and that is a call written wrong, never a silent loss.
    ///
    /// NOTHING IS GUESSED: a parser that is not told an argument's type guesses one, so a
    /// block whose form marks no types is read twice, the second time with every argument the
    /// first one found declared as what its form says it is.
    fn calls(&self, block: &str) -> Result<Vec<Call>, String> {
        let g = self.g;
        // a JSON body naming a tool with no `arguments` is malformed, as in our own form (the
        // crate would read it as `{}`; owner, 2026-12-03)
        if let Some(body) = block
            .strip_prefix(hermes_open())
            .filter(|_| self.form.holds == Holds::Json)
        {
            let v = serde_json::Deserializer::from_str(body.trim_start())
                .into_iter::<Value>()
                .next();
            if let Some(Ok(v)) = v {
                if v.get("name").is_some() && v.get("arguments").is_none() {
                    return Err(crate::model_format::texts::FAULT_NO_ARGUMENTS.to_string());
                }
            }
        }
        let calls = match self.form.holds {
            Holds::Json | Holds::Elements => self.parse(block, &tools(g, &[], |_| json!({})))?,
            Holds::Texts => {
                let first = self.parse(block, &tools(g, &[], |a| text_types(g, a)))?;
                let calls = self.parse(block, &tools(g, &first, |a| text_types(g, a)))?;
                if let Some(why) = self.left_out(block).filter(|_| !calls.is_empty()) {
                    return Err(why);
                }
                // an object of a `send` that is no JSON the parser leaves as its text
                for (c, k) in calls.iter().flat_map(|c| objects(g).map(|k| (c, k))) {
                    let text = c.arguments.get(k).and_then(Value::as_str);
                    if let Some(e) = text
                        .filter(|t| t.trim_start().starts_with('{'))
                        .and_then(|t| serde_json::from_str::<Value>(t).err())
                    {
                        let why = crate::model_format::texts::FAULT_ARGS_NOT_JSON;
                        return Err(format!("{k}: {why}{e}"));
                    }
                }
                calls
                    .into_iter()
                    .map(|c| Call {
                        name: xml::name_in(&c.name),
                        arguments: match c.arguments {
                            Value::Object(m) => {
                                m.into_iter().map(|(k, v)| (xml::name_in(&k), v)).collect()
                            }
                            other => other,
                        },
                    })
                    .map(lay_out)
                    .collect()
            }
            Holds::Notation => {
                let nulls = |a: &Map<String, Value>| {
                    Value::Object(a.iter().map(|(k, v)| (k.clone(), nulls_only(v))).collect())
                };
                let first = self.parse(block, &tools(g, &[], |_| json!({})))?;
                let n = self.form.notation.as_ref().expect("a notation");
                self.parse(block, &tools(g, &first, nulls))?
                    .into_iter()
                    .map(|c| Call {
                        name: xml::name_in(&c.name),
                        arguments: n.read(c.arguments),
                    })
                    .collect()
            }
        };
        if calls.is_empty() {
            return Err(super::unread());
        }
        Ok(calls)
    }

    /// What a parser of texts leaves out of `block` without a word: an argument that never
    /// closes, and a second call, whose arguments it gives to the first.
    fn left_out(&self, block: &str) -> Option<String> {
        use crate::model_format::{fill, texts};
        let tags = &self.form.call_tags;
        let closes = |t: &str| t.starts_with("</");
        // an argument stands between an opener and the closer the template writes next
        let around: Vec<(&str, &str)> = tags
            .windows(2)
            .filter(|w| !closes(&w[0]) && closes(&w[1]))
            .map(|w| (w[0].as_str(), w[1].as_str()))
            .collect();
        let mut seen = vec![0usize; around.len()];
        // the block without its arguments
        let (mut left, mut at) = (String::new(), 0usize);
        while let Some((open, i)) = around
            .iter()
            .enumerate()
            .filter_map(|(i, (o, _))| block[at..].find(o).map(|n| (at + n, i)))
            .min()
        {
            let (tag, close) = around[i];
            let body = open + tag.len();
            let Some(end) = block[body..].find(close).map(|c| body + c) else {
                let shown = block[open..]
                    .find('>')
                    .map_or(tag, |e| &block[open..=open + e]);
                return Some(fill(
                    texts::FAULT_NOT_CLOSED,
                    &[("path", shown), ("close", close)],
                ));
            };
            seen[i] += 1;
            left.push_str(&block[at..open]);
            at = end + close.len();
        }
        left.push_str(&block[at..]);
        if seen.iter().any(|n| *n != seen[0]) {
            // a name with no value, or a value with no name
            return Some(super::unread());
        }
        // an opener written twice in a row opens one call
        let names = |after: &str| {
            let after = after.trim_start();
            !after.is_empty() && !tags.iter().any(|t| after.starts_with(t.as_str()))
        };
        let calls = tags
            .iter()
            .filter(|t| !closes(t) && !around.iter().any(|(o, _)| o == t))
            .map(|t| {
                left.match_indices(t.as_str())
                    .filter(|(o, _)| names(&left[o + t.len()..]))
                    .count()
            })
            .max()?;
        (calls > 1).then(|| {
            fill(
                texts::FAULT_BLOCKS,
                &[("read", "1"), ("blocks", &calls.to_string())],
            )
        })
    }

    /// What the crate's parser reads in `block`, told the tools `known`.
    fn parse(
        &self,
        block: &str,
        known: &[openai_protocol::common::Tool],
    ) -> Result<Vec<Call>, String> {
        let p = self
            .factory
            .registry()
            .create_parser(self.parser)
            .ok_or_else(|| {
                crate::REFUSALS.render("dialect.no_parser", &[("parser", &self.parser.to_string())])
            })?;
        // tool-parser is pinned `=1.11.0`; its `parse_complete_with_tools` awaits nothing (every
        // dialect round trip in `tests.rs` finishes at once). A bump re-checks that: a parser that
        // awaits would read as "did not finish" here, and the round trips fail.
        let out = p
            .parse_complete_with_tools(block, known)
            .now_or_never()
            .ok_or(crate::REFUSALS.text("dialect.parser_unfinished"))?;
        let (_, items) = out.map_err(|e| e.to_string())?;
        items
            .into_iter()
            .map(|c| {
                let mut arguments: Value =
                    serde_json::from_str(&c.function.arguments).map_err(|e| {
                        format!("{}{e}", crate::model_format::texts::FAULT_ARGS_NOT_JSON)
                    })?;
                // some of the crate's parsers hand over what is no object as `{"value": it}`
                let wrapped = arguments
                    .as_object()
                    .filter(|m| m.len() == 1)
                    .and_then(|m| m.get("value"))
                    .filter(|v| v.is_string());
                if let Some(mut held) = wrapped.cloned() {
                    object_from_text(&mut held);
                    if held.is_object() {
                        arguments = held;
                    }
                }
                Ok(Call::of_json(self.g, &c.function.name, arguments))
            })
            .collect()
    }

    /// The object a text answers with, as [`Form::value`] writes it.
    fn value_in(&self, text: &str) -> Option<Map<String, Value>> {
        if let Some(t) = &self.form.elements {
            let at = text.find(t.name_open)?;
            return Some(xml::bare(t, &text[at..]).0);
        }
        if self.form.notation.is_none() {
            return super::object_in(text);
        }
        // the object, put where the arguments of a call stand
        let call = self
            .form
            .write(&[Call {
                name: self.g.tool("send").to_string(),
                arguments: json!({}),
            }])
            .ok()?;
        let block = call.replacen("{}", &text[text.find('{')?..=text.rfind('}')?], 1);
        match self.calls(&block).ok()?.pop()?.arguments {
            Value::Object(m) => Some(m),
            _ => None,
        }
    }
}

/// The call a piece of a block holds whose values are elements; `cut`: the text ends in it.
fn element_call(t: &xml::Tags, piece: &str, cut: bool) -> What {
    let Some(at) = piece.find(t.call_open) else {
        return What::Fault(super::unread(), Vec::new());
    };
    match xml::block(t, &piece[at..]).1 {
        What::Open(why, calls) if !cut => What::Fault(why, calls),
        what => what,
    }
}

/// Where the call of a block with no closer ends: past the JSON value it holds, or at the
/// end of the text when it holds none.
fn message_end(text: &str, body: usize) -> usize {
    text[body..]
        .find('{')
        .and_then(|o| {
            let at = body + o;
            let mut de = serde_json::Deserializer::from_str(&text[at..]).into_iter::<Value>();
            matches!(de.next(), Some(Ok(_))).then(|| at + de.byte_offset())
        })
        .unwrap_or(text.len())
}
