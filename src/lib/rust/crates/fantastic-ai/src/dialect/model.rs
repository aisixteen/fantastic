//! The MODEL dialects: a model family's own call form. The `tool-parser` crate reads a
//! block of it; the family's own chat template (bundled under `templates/`, rendered with
//! minijinja) writes calls.

use super::native::{hermes_open, native_blocks, thought_tags};
use super::parts::{Blocks, What};
use super::{Call, Dialect, Reader, FORM_BLOCK};
use crate::grammar::Grammar;
use futures_util::FutureExt;
use minijinja::{context, Environment, Error, ErrorKind};
use serde_json::{json, Map, Value};
use tool_parser::ParserFactory;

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

pub(super) fn model_dialect(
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
    let write = move |calls: &[Call]| -> Result<String, String> {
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
    // what opens a block of this family: the marks its parser takes, a mark that only holds
    // another one left out
    let probe = ParserFactory::new().registry().create_parser(parser);
    let takes = |open: &str| probe.as_ref().is_some_and(|p| p.has_tool_markers(open));
    let mut marks: Vec<(&'static str, &'static str)> = native_blocks(g)
        .into_iter()
        .filter(|(open, _)| takes(open))
        .collect();
    let all = marks.clone();
    marks.retain(|(open, _)| !all.iter().any(|(o, _)| o != open && open.contains(o)));
    let openers: Vec<&'static str> = marks.iter().map(|(open, _)| *open).collect();
    // what the template writes ahead of a call's opener, up to the tool's name: read off one
    // call it wrote
    let tool = g.tool("done");
    let one = write(&[Call {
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
    let family = Family {
        g,
        parser,
        typed,
        marks,
        per_call,
        factory: ParserFactory::new(),
    };
    Dialect {
        id,
        grammar: g,
        form: FORM_BLOCK,
        rows_are_its_text: false,
        reader: Reader::Blocks(Blocks {
            openers,
            ahead,
            block: Box::new(move |text| family.block(text)),
        }),
        calls: Box::new(write),
        reply: Box::new(|v| Ok(crate::tool_parse::render_reply(v))),
    }
}

/// How a family's call block is read: by the crate's parser, one block at a time.
struct Family {
    g: &'static Grammar,
    parser: &'static str,
    /// Its body is JSON: every value keeps its own type.
    typed: bool,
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
    fn calls(&self, block: &str) -> Result<Vec<Call>, String> {
        // a JSON body naming a tool with no `arguments` is malformed, as in our own form (the
        // crate would read it as `{}`; owner, 2026-12-03)
        if self.typed {
            let body = block[hermes_open().len()..].trim_start();
            let v = serde_json::Deserializer::from_str(body)
                .into_iter::<Value>()
                .next();
            if let Some(Ok(v)) = v {
                if v.get("name").is_some() && v.get("arguments").is_none() {
                    return Err(crate::model_format::texts::FAULT_NO_ARGUMENTS.to_string());
                }
            }
        }
        let p = self
            .factory
            .registry()
            .create_parser(self.parser)
            .ok_or_else(|| {
                crate::REFUSALS
                    .render("dialect.no_parser", &[("parser", &self.parser.to_string())])
            })?;
        // tool-parser is pinned `=1.11.0`; its `parse_complete_with_tools` awaits nothing (every
        // dialect round trip in `tests.rs` finishes at once). A bump re-checks that: a parser that
        // awaits would read as "did not finish" here, and the round trips fail.
        let out = p
            .parse_complete_with_tools(block, &tools(self.g))
            .now_or_never()
            .ok_or(crate::REFUSALS.text("dialect.parser_unfinished"))?;
        let (_, items) = out.map_err(|e| e.to_string())?;
        let calls = items
            .into_iter()
            .map(|c| {
                let args: Value = serde_json::from_str(&c.function.arguments).map_err(|e| {
                    format!("{}{e}", crate::model_format::texts::FAULT_ARGS_NOT_JSON)
                })?;
                Ok(Call {
                    name: c.function.name,
                    arguments: if self.typed {
                        args
                    } else {
                        decode(self.g, args)
                    },
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        if calls.is_empty() {
            return Err(super::unread());
        }
        Ok(calls)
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
