//! THE DIALECT LAYER: our calls ↔ the text a model writes.
//!
//! A call is PURE JSON: `{"name": …, "arguments": {"routing": …, "payload": …}}` ([`Call`]).
//! [`for_model`] picks the model's [`Dialect`] — two functions, `render` (calls → the model's
//! own call text) and `parse` (model text → calls) — declared once in [`DIALECTS`], first
//! match wins:
//! - CRATE: the `tool-parser` crate parses; the model's OWN chat template (bundled under
//!   `templates/`, rendered with minijinja) renders. `routing`/`payload` travel as JSON
//!   strings, so a format that writes nested values untyped (Gemma) keeps their types.
//! - CUSTOM: a hand-written pair, for a model no crate parser reads (none yet; the slot is
//!   [`Source::Custom`]).
//! - DEFAULT: our own pure-JSON form, `<call>{json}</call>`, for every model not declared
//!   (hosted Claude, Gemini, GPT included: they are taught it).

use std::sync::{Arc, OnceLock};

use futures_util::FutureExt;
use minijinja::{context, Environment, Error, ErrorKind};
use serde_json::{json, Map, Value};
use tool_parser::ParserFactory;

/// One call, pure JSON.
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    /// The tool's name (`send`, `done`, `stop`).
    pub name: String,
    /// Its arguments: `routing` and `payload` for a `send`.
    pub arguments: Value,
}

type RenderFn = dyn Fn(&[Call]) -> Result<String, String> + Send + Sync;
type ParseFn = dyn Fn(&str) -> Result<(String, Vec<Call>), String> + Send + Sync;

/// A model's call dialect: render our calls in its text, parse its text into our calls.
pub struct Dialect {
    /// The declared id (`json` for the default).
    pub id: &'static str,
    /// Our calls → the model's own call text.
    pub render: Box<RenderFn>,
    /// The model's text → (its prose, our calls).
    pub parse: Box<ParseFn>,
}

/// Where a declared model's two functions come from.
enum Source {
    /// The crate's parser `parser`, the bundled chat template `template`.
    Crate { parser: &'static str, template: &'static str },
    /// A hand-written pair (none yet).
    #[allow(dead_code)]
    Custom(fn() -> Dialect),
}

/// THE DECLARATIONS: (id, model-id fragments matched case-insensitively, source). Order
/// matters: the first entry with a matching fragment wins.
const DIALECTS: &[(&str, &[&str], Source)] = &[
    ("qwen38", &["qwen3.8"], crate_src("qwen_xml", include_str!("templates/qwen38.jinja"))),
    ("qwen35", &["qwen3.5", "qwen3.6"], crate_src("qwen_xml", include_str!("templates/qwen35.jinja"))),
    ("qwen3coder", &["qwen3-coder"], crate_src("qwen_xml", include_str!("templates/qwen3coder.jinja"))),
    ("qwen3", &["qwen3"], crate_src("qwen", include_str!("templates/qwen3.jinja"))),
    ("qwen25", &["qwen2.5"], crate_src("qwen", include_str!("templates/qwen25.jinja"))),
    ("deepseek_v31", &["deepseek-v3.1"], crate_src("deepseek31", include_str!("templates/deepseek_v31.jinja"))),
    ("deepseek_v3", &["deepseek-v3"], crate_src("deepseek", include_str!("templates/deepseek_v3.jinja"))),
    ("glm47", &["glm-4.7", "glm-5"], crate_src("glm47_moe", include_str!("templates/glm47.jinja"))),
    ("glm46", &["glm-4.6"], crate_src("glm45_moe", include_str!("templates/glm46.jinja"))),
    ("glm45", &["glm-4.5"], crate_src("glm45_moe", include_str!("templates/glm45.jinja"))),
    ("kimi_k2", &["kimi-k2"], crate_src("kimik2", include_str!("templates/kimi_k2.jinja"))),
    ("minimax_m3", &["minimax-m3"], crate_src("minimax_m3", include_str!("templates/minimax_m3.jinja"))),
    ("minimax_m2", &["minimax"], crate_src("minimax_m2", include_str!("templates/minimax_m2.jinja"))),
    ("gemma4", &["gemma-4", "gemma4"], crate_src("gemma4", include_str!("templates/gemma4.jinja"))),
    ("inkling", &["inkling"], crate_src("inkling", include_str!("templates/inkling.jinja"))),
    ("granite", &["granite"], crate_src("qwen", include_str!("templates/granite.jinja"))),
];

const fn crate_src(parser: &'static str, template: &'static str) -> Source {
    Source::Crate { parser, template }
}

/// The dialect for `model` (built once per declared id).
pub fn for_model(model: &str) -> Arc<Dialect> {
    static BUILT: OnceLock<Vec<(&'static str, &'static [&'static str], Arc<Dialect>)>> = OnceLock::new();
    static DEFAULT: OnceLock<Arc<Dialect>> = OnceLock::new();
    let all = BUILT.get_or_init(|| {
        DIALECTS
            .iter()
            .map(|(id, frags, src)| {
                let d = match src {
                    Source::Crate { parser, template } => crate_dialect(id, parser, template),
                    Source::Custom(make) => make(),
                };
                (*id, *frags, Arc::new(d))
            })
            .collect()
    });
    let m = model.to_ascii_lowercase();
    all.iter()
        .find(|(_, frags, _)| frags.iter().any(|f| m.contains(f)))
        .map(|(_, _, d)| d.clone())
        .unwrap_or_else(|| DEFAULT.get_or_init(|| Arc::new(default_dialect())).clone())
}

// ─── DEFAULT: our pure JSON ──────────────────────────────────────────────────

const OPEN: &str = "<call>";
const CLOSE: &str = "</call>";

fn default_dialect() -> Dialect {
    Dialect {
        id: "json",
        render: Box::new(|calls| {
            Ok(calls
                .iter()
                .map(|c| format!("{OPEN}{}{CLOSE}", json!({"name": c.name, "arguments": c.arguments})))
                .collect::<Vec<_>>()
                .join("\n"))
        }),
        parse: Box::new(|text| {
            let (mut prose, mut calls, mut rest) = (String::new(), vec![], text);
            while let Some(i) = rest.find(OPEN) {
                prose.push_str(&rest[..i]);
                let body = &rest[i + OPEN.len()..];
                // the JSON value ends the call, not the first `</call>`: a file's text may hold one
                let lead = body.len() - body.trim_start().len();
                let mut de = serde_json::Deserializer::from_str(&body[lead..]).into_iter::<Value>();
                let v = de.next().ok_or("a <call> holds no JSON")?.map_err(|e| format!("a call is not JSON: {e}"))?;
                let after = &body[lead + de.byte_offset()..];
                let j = after.find(|c: char| !c.is_whitespace()).unwrap_or(after.len());
                let tail = after[j..].strip_prefix(CLOSE).ok_or("a <call> is not closed after its JSON")?;
                let name = v["name"].as_str().ok_or("a call names no tool")?.to_string();
                calls.push(Call { name, arguments: v.get("arguments").cloned().unwrap_or(json!({})) });
                rest = tail;
            }
            prose.push_str(rest);
            Ok((prose, calls))
        }),
    }
}

// ─── CRATE: the crate parses, the model's own template renders ───────────────

/// The argument keys that travel as JSON strings (typed values survive every format).
const AS_STRING: [&str; 2] = ["routing", "payload"];

fn encode(args: &Value) -> Value {
    let mut m = args.as_object().cloned().unwrap_or_default();
    for k in AS_STRING {
        if let Some(v) = m.get(k).cloned() {
            m.insert(k.into(), Value::String(v.to_string()));
        }
    }
    Value::Object(m)
}

fn decode(mut args: Value) -> Value {
    if let Some(m) = args.as_object_mut() {
        for k in AS_STRING {
            if let Some(Value::String(s)) = m.get(k).cloned() {
                if let Ok(v @ Value::Object(_)) = serde_json::from_str::<Value>(&s) {
                    m.insert(k.into(), v);
                }
            }
        }
    }
    args
}

/// The tool schema the crate is given: every key a string (the AS_STRING keys) or untyped.
fn tools() -> Vec<openai_protocol::common::Tool> {
    let props: Map<String, Value> = AS_STRING.iter().map(|k| (k.to_string(), json!({"type": "string"}))).collect();
    ["send", "done", "stop"]
        .iter()
        .filter_map(|n| {
            serde_json::from_value(json!({"type": "function", "function": {"name": n, "parameters": {"type": "object", "properties": props}}})).ok()
        })
        .collect()
}

fn env_for(template: &'static str) -> Environment<'static> {
    let mut env = Environment::new();
    minijinja_contrib::add_to_environment(&mut env);
    env.set_unknown_method_callback(minijinja_contrib::pycompat::unknown_method_callback);
    env.add_function("raise_exception", |m: String| -> Result<String, Error> { Err(Error::new(ErrorKind::InvalidOperation, m)) });
    env.add_function("strftime_now", |_f: String| -> String { String::new() });
    env.add_filter("tojson", |v: minijinja::Value, _kw: minijinja::value::Kwargs| -> Result<String, Error> {
        serde_json::to_value(&v).map(|j| j.to_string()).map_err(|e| Error::new(ErrorKind::InvalidOperation, e.to_string()))
    });
    env.add_template_owned("chat", strip_hf_tags(template)).expect("a bundled template loads");
    env
}

/// HF-only no-op tags minijinja does not know (`{% generation %}` assistant-mask markers).
fn strip_hf_tags(t: &str) -> String {
    let (mut out, mut rest) = (String::new(), t);
    while let Some(i) = rest.find("{%") {
        let Some(j) = rest[i..].find("%}") else { break };
        let tag = &rest[i..i + j + 2];
        let inner = tag.trim_start_matches("{%").trim_end_matches("%}").trim_matches(|c: char| c == '-' || c.is_whitespace());
        out.push_str(&rest[..i]);
        if inner != "generation" && inner != "endgeneration" {
            out.push_str(tag);
        }
        rest = &rest[i + j + 2..];
    }
    out.push_str(rest);
    out
}

fn crate_dialect(id: &'static str, parser: &'static str, template: &'static str) -> Dialect {
    let env = env_for(template);
    let render = move |calls: &[Call]| -> Result<String, String> {
        let t = env.get_template("chat").map_err(|e| e.to_string())?;
        let tl = json!(tools());
        let tc = |as_str: bool| -> Value {
            Value::Array(calls.iter().enumerate().map(|(i, c)| {
                let a = encode(&c.arguments);
                json!({"id": format!("functions.{}:{i}", c.name), "type": "function", "function": {"name": c.name, "arguments": if as_str { json!(a.to_string()) } else { a }}})
            }).collect())
        };
        let go = |msgs: Value, gen: bool| t.render(context! { messages => msgs, tools => tl.clone(), add_generation_prompt => gen });
        let user = json!({"role": "user", "content": "go"});
        let pre = go(json!([user]), true).map_err(|e| e.to_string())?;
        // the assistant turn holding the calls: as objects, else as JSON strings (templates differ)
        let mut full = Err(String::new());
        for (as_str, content) in [(false, ""), (true, ""), (false, " "), (true, " ")] {
            if let Ok(s) = go(json!([user, {"role": "assistant", "content": content, "tool_calls": tc(as_str)}]), false) {
                full = Ok(s);
                break;
            }
        }
        let full = full.map_err(|_| format!("{id}: the template refuses these calls"))?;
        // the end-of-turn suffix: what follows a plain text answer
        const MARK: &str = "\u{2063}MARK\u{2063}";
        let plain = go(json!([user, {"role": "assistant", "content": MARK}]), false).unwrap_or_default();
        let eot = plain.split_once(MARK).map(|(_, e)| e.to_string()).unwrap_or_default();
        let seg = segment(&pre, &full);
        Ok(seg.strip_suffix(eot.as_str()).unwrap_or(&seg).trim().to_string())
    };
    let factory = ParserFactory::new();
    let parse = move |text: &str| -> Result<(String, Vec<Call>), String> {
        let p = factory.registry().create_parser(parser).ok_or_else(|| format!("no crate parser {parser}"))?;
        let out = p.parse_complete_with_tools(text, &tools()).now_or_never().ok_or("the parser did not finish")?;
        let (prose, items) = out.map_err(|e| e.to_string())?;
        let calls = items
            .into_iter()
            .map(|c| {
                let args: Value = serde_json::from_str(&c.function.arguments).map_err(|e| format!("arguments are not JSON: {e}"))?;
                Ok(Call { name: c.function.name, arguments: decode(args) })
            })
            .collect::<Result<_, String>>()?;
        Ok((prose, calls))
    };
    Dialect { id, render: Box::new(render), parse: Box::new(parse) }
}

/// The assistant turn's text: `full` past the generation prompt `pre`.
fn segment(pre: &str, full: &str) -> String {
    if let Some(s) = full.strip_prefix(pre) {
        return s.to_string();
    }
    let common = pre.char_indices().zip(full.chars()).take_while(|((_, a), b)| a == b).last().map(|((i, c), _)| i + c.len_utf8()).unwrap_or(0);
    let cut = full[..common].rfind('\n').map(|i| i + 1).unwrap_or(0);
    full[cut..].to_string()
}

#[cfg(test)]
mod tests;
