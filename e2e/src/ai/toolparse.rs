//! TOOL-CALL PARSING, as the kernel reads a model's text — a port of
//! `ai_core/tool_parse.py` (the harness never links the product; a test's own reader
//! of "what the model called" must agree with the dispatcher, so it carries the same
//! grammar and is checked against the same shapes).
//!
//! The grammar is tag-delimited, args INLINE, no JSON anywhere:
//!
//! ```text
//! <call name="send"><routing><target_id>notes</target_id></routing>
//! <payload><type>patch</type><bytes>…verbatim, ends at the first closer…</bytes></payload></call>
//! ```
//!
//! `bytes` is VERBATIM (held here as the text it is). An element with child elements
//! is a map, children all named `item` a list, text the TEXT AS WRITTEN (the kernel's
//! reader never types a value: `<to>42</to>` is the recipient "42"). Nothing is repaired: a call that does not parse is a
//! [`Malformed`] with its fault named.

use super::grammar::{self, BYTES_CLOSE, BYTES_OPEN, CLOSE, OPEN};
use regex::Regex;
use serde_json::{Map, Value};
use std::sync::OnceLock;

/// The tools; any other `name` is refused with the shape.
pub const TOOLS: [&str; 4] = ["send", "done", "await", "inquiry_answer"];
const ROUTING_TAG: &str = "routing";
const PAYLOAD_TAG: &str = "payload";
/// Call-level fields of a `send`; everything else in the call is the payload.
pub const ROUTING: [&str; 8] = ["target_id", "to", "re", "reply_to", "title", "timeout", "retries", "id"];

fn head_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r#"(?s)^\s*name\s*=\s*"([A-Za-z_]\w*)"\s*>"#).expect("the head regex"))
}

fn tag_re() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"<([A-Za-z_$][\w$.\-]*)>").expect("the element regex"))
}

/// A call-shaped block that does not parse: the fault, named for the model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Malformed(pub String);

impl std::fmt::Display for Malformed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// One parsed call.
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    /// The tool: `send`, `done`, `await`, `inquiry_answer`.
    pub name: String,
    /// A `send`: `target_id`/`to`/`re`/… and `payload`; other tools: the children.
    pub arguments: Value,
}

fn mal<T>(s: impl Into<String>) -> Result<T, Malformed> {
    Err(Malformed(s.into()))
}

fn head40(s: &str) -> String {
    s.trim().chars().take(40).collect()
}

/// `(name, raw)` of every child element of `body`, in order. Text between elements
/// must be whitespace; `bytes` runs verbatim to its first closer.
fn elements(body: &str) -> Result<Vec<(String, String)>, Malformed> {
    let mut out = Vec::new();
    let mut pos = 0;
    let tail;
    loop {
        let Some(c) = tag_re().captures_at(body, pos) else {
            tail = &body[pos..];
            break;
        };
        let m = c.get(0).expect("whole match");
        let between = &body[pos..m.start()];
        if !between.trim().is_empty() {
            return mal(format!(
                "text outside a tag (`{}`) — every argument is its own `<name>…</name>` element",
                head40(between)
            ));
        }
        let name = c[1].to_string();
        let closer = format!("</{name}>");
        if name == "bytes" {
            let Some(e) = body[m.end()..].find(&closer) else {
                return mal("`<bytes>` opened and never closed — close the document with `</bytes>`, then the call with `</call>`");
            };
            out.push((name, body[m.end()..m.end() + e].to_string()));
            pos = m.end() + e + closer.len();
            continue;
        }
        let Some(end) = matching_close(body, &name, m.end()) else {
            return mal(format!("`<{name}>` opened and never closed with `{closer}`"));
        };
        out.push((name, body[m.end()..end].to_string()));
        pos = end + closer.len();
    }
    if !tail.trim().is_empty() {
        return mal(format!(
            "text after the last tag (`{}`) — every argument is its own `<name>…</name>` element",
            head40(tail)
        ));
    }
    Ok(out)
}

/// The closer of `<name>` opened just before `start`, honouring nesting of the SAME
/// name and skipping `<bytes>` values inside.
fn matching_close(body: &str, name: &str, start: usize) -> Option<usize> {
    let (opener, closer) = (format!("<{name}>"), format!("</{name}>"));
    let (mut depth, mut i) = (1usize, start);
    while depth > 0 {
        let c = body[i..].find(&closer).map(|p| i + p)?;
        let o = body[i..].find(&opener).map(|p| i + p);
        let b = body[i..].find(BYTES_OPEN).map(|p| i + p);
        let nxt = [Some(c), o, b].into_iter().flatten().min()?;
        if Some(nxt) == b {
            let e = body[nxt + BYTES_OPEN.len()..].find(BYTES_CLOSE)?;
            i = nxt + BYTES_OPEN.len() + e + BYTES_CLOSE.len();
        } else if Some(nxt) == o {
            depth += 1;
            i = nxt + opener.len();
        } else {
            depth -= 1;
            if depth == 0 {
                return Some(c);
            }
            i = c + closer.len();
        }
    }
    None
}

fn value(name: &str, raw: &str) -> Result<Value, Malformed> {
    if name == "bytes" {
        return Ok(Value::String(raw.to_string()));
    }
    if tag_re().find(raw).is_none() || !raw.trim().starts_with('<') {
        return Ok(Value::String(raw.trim().to_string()));
    }
    let kids = elements(raw)?;
    if kids.is_empty() {
        return Ok(Value::String(raw.trim().to_string()));
    }
    if kids.iter().all(|(k, _)| k == "item") {
        let mut v = Vec::new();
        for (k, r) in &kids {
            v.push(value(k, r)?);
        }
        return Ok(Value::Array(v));
    }
    let mut out = Map::new();
    for (k, r) in &kids {
        if out.contains_key(k) {
            return mal(format!(
                "duplicate `<{k}>` — a list is one tag whose children are all `<item>`: `<{k}><item>…</item><item>…</item></{k}>`"
            ));
        }
        out.insert(k.clone(), value(k, r)?);
    }
    Ok(Value::Object(out))
}

fn recipients(to: Value) -> Option<Vec<Value>> {
    let list: Vec<Value> = match to {
        Value::String(s) if !s.trim().is_empty() => vec![Value::String(s.trim().to_string())],
        Value::Array(a) => a
            .iter()
            .map(|t| text_of(t).trim().to_string())
            .filter(|t| !t.is_empty())
            .map(Value::String)
            .collect(),
        _ => return None,
    };
    (!list.is_empty()).then_some(list)
}

fn text_of(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "None".into(),
        other => other.to_string(),
    }
}

fn nonblank(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string)
}

/// The routing half of a call: `target_id`, `to`, then the call-level names, then the
/// payload — the one shape both forms end in.
fn assemble(mut routing: Map<String, Value>, payload: Value, who: &str) -> Result<Call, Malformed> {
    let target = routing.shift_remove("target_id");
    let to = routing.shift_remove("to").and_then(recipients);
    if nonblank(target.as_ref()).is_none() && to.is_none() {
        return mal(who.to_string());
    }
    let mut args = Map::new();
    if let Some(t) = nonblank(target.as_ref()) {
        args.insert("target_id".into(), Value::String(t));
    }
    if let Some(to) = to {
        args.insert("to".into(), Value::Array(to));
    }
    for key in &ROUTING[2..] {
        if let Some(v) = routing.shift_remove(*key) {
            args.insert((*key).to_string(), v);
        }
    }
    args.insert("payload".into(), payload);
    Ok(Call { name: "send".into(), arguments: Value::Object(args) })
}

/// Parse the text between `<call` and `</call>`. `Ok(None)` for a block that is not a
/// call at all (no `name="…">` head); `Err` for a call-shaped one that does not parse.
///
/// # Errors
/// [`Malformed`], with the fault named.
pub fn parse_call(block: &str) -> Result<Option<Call>, Malformed> {
    let Some(m) = head_re().captures(block) else {
        let head = block.split('>').next().unwrap_or("").trim();
        if !head.starts_with("name=") {
            return Ok(None);
        }
        return mal("the call head must be exactly `name=\"<tool>\"` — nothing else before `>`");
    };
    let name = m[1].to_string();
    if !TOOLS.contains(&name.as_str()) {
        return mal(format!(
            "`{name}` is not a tool — the tools are {}. A VERB goes in `<type>`: `<call name=\"send\"><routing><target_id>…</target_id></routing><payload><type>{name}</type></payload></call>`",
            TOOLS.join(", ")
        ));
    }
    let body = &block[m.get(0).expect("whole match").end()..];
    let mut fields = Map::new();
    for (k, v) in elements(body)? {
        if fields.contains_key(&k) {
            return mal(format!(
                "duplicate `<{k}>` — a list is one tag whose children are all `<item>`: `<{k}><item>…</item><item>…</item></{k}>`"
            ));
        }
        let val = value(&k, &v)?;
        fields.insert(k, val);
    }
    if name != "send" {
        return Ok(Some(Call { name, arguments: Value::Object(fields) }));
    }
    if fields.contains_key(ROUTING_TAG) {
        return routed(fields).map(Some);
    }
    let mut routing = Map::new();
    for key in ROUTING {
        if let Some(v) = fields.shift_remove(key) {
            routing.insert(key.to_string(), v);
        }
    }
    assemble(
        routing,
        Value::Object(fields),
        "a send names its target: `<target_id>agent id</target_id>`, or several recipients as `<to><item>id</item><item>id</item></to>`",
    )
    .map(Some)
}

/// A `send` in the routing form: `<routing>` (the `ROUTING` names only) and
/// `<payload>` (any content), nothing else beside them.
fn routed(mut fields: Map<String, Value>) -> Result<Call, Malformed> {
    let form = "a routed call is `<call name=\"send\"><routing><target_id>agent id</target_id>…</routing><payload><type>verb</type>…</payload></call>`";
    for k in fields.keys() {
        if k != ROUTING_TAG && k != PAYLOAD_TAG {
            return mal(format!("`<{k}>` beside `<routing>` — every argument goes inside `<payload>`; {form}"));
        }
    }
    let Some(Value::Object(routing)) = fields.shift_remove(ROUTING_TAG) else {
        return mal(format!("`<routing>` holds tags such as `<target_id>`; {form}"));
    };
    let payload = match fields.shift_remove(PAYLOAD_TAG) {
        None => Value::Object(Map::new()),
        Some(Value::String(s)) if s.trim().is_empty() => Value::Object(Map::new()),
        Some(p @ Value::Object(_)) => p,
        Some(_) => return mal(format!("`<payload>` holds the message as tags (`<type>verb</type>…`); {form}")),
    };
    for k in routing.keys() {
        if !ROUTING.contains(&k.as_str()) {
            return mal(format!(
                "`<{k}>` is not a routing field — the routing fields are {}; an argument of the verb goes inside `<payload>`",
                ROUTING.join(", ")
            ));
        }
    }
    assemble(
        routing,
        payload,
        "a routed send names its target in `<routing>`: `<target_id>agent id</target_id>`, or several recipients as `<to><item>id</item><item>id</item></to>`",
    )
}

/// A value in the call grammar: a map's keys are tags, a list is `<item>`s, a bool and a
/// null the way Python prints them. What a scripted model writes its payloads with.
#[must_use]
pub fn xml(v: &Value) -> String {
    match v {
        Value::Object(m) => m.iter().map(|(k, x)| format!("<{k}>{}</{k}>", xml(x))).collect(),
        Value::Array(a) => a.iter().map(|x| format!("<item>{}</item>", xml(x))).collect(),
        Value::String(s) => s.clone(),
        Value::Bool(b) => if *b { "True" } else { "False" }.to_string(),
        Value::Null => "None".to_string(),
        Value::Number(n) => n.to_string(),
    }
}

/// `{name, arguments}` as the ONE grammar's text (what a signature compares, and what
/// anything that shows a call prints).
#[must_use]
pub fn render_call(name: &str, arguments: &Value) -> String {
    let mut args = arguments.as_object().cloned().unwrap_or_default();
    if name == "send" {
        let payload = match args.shift_remove("payload") {
            Some(Value::Object(p)) => p,
            _ => Map::new(),
        };
        let routing: Map<String, Value> =
            ROUTING.iter().filter_map(|k| args.get(*k).map(|v| ((*k).to_string(), v.clone()))).collect();
        if payload.keys().any(|k| ROUTING.contains(&k.as_str()) || k == ROUTING_TAG) {
            let body = render_field(ROUTING_TAG, &Value::Object(routing)) + &render_field(PAYLOAD_TAG, &Value::Object(payload));
            return format!("<call name=\"{name}\">\n{body}</call>");
        }
        let mut flat = routing;
        flat.extend(payload);
        args = flat;
    }
    let body: String = args.iter().map(|(k, v)| render_field(k, v)).collect();
    format!("<call name=\"{name}\">\n{body}</call>")
}

fn render_field(name: &str, v: &Value) -> String {
    if name == "bytes" {
        return format!("<bytes>{}</bytes>\n", text_of(v));
    }
    match v {
        Value::Object(m) => {
            let inner: String = m.iter().map(|(k, x)| render_field(k, x)).collect();
            format!("<{name}>{inner}</{name}>\n")
        }
        Value::Array(a) => {
            let inner: String = a.iter().map(|x| render_field("item", x)).collect();
            format!("<{name}>{inner}</{name}>\n")
        }
        other => format!("<{name}>{}</{name}>\n", text_of(other)),
    }
}

/// `(block, call | fault, terminated)` of every envelope found, in document order. A
/// block with neither a call nor a fault is a mention in prose, stepped over.
fn scan(text: &str) -> Vec<(Result<Call, Malformed>, bool)> {
    let mut out = Vec::new();
    for env in grammar::envelopes_in(text) {
        if env.wrapper.is_some() {
            continue; // a call inside a wrapper tag is refused, not dispatched
        }
        let block = &text[env.body..env.end.unwrap_or(text.len())];
        match parse_call(block) {
            Ok(Some(call)) => out.push((Ok(call), env.end.is_some())),
            Ok(None) => {}
            Err(f) => out.push((Err(f), env.end.is_some())),
        }
    }
    out
}

/// Every finalized call in a complete string. A call with no closer is NOT a call:
/// the model stopped before it closed, so nothing is dispatched.
#[must_use]
pub fn extract_tool_calls(text: &str) -> Vec<Call> {
    scan(text).into_iter().filter_map(|(c, done)| c.ok().filter(|_| done)).collect()
}

/// The faults of the terminated envelopes that opened as a call and did not parse, in
/// order. (An unterminated block was cut, not malformed: the cut marker says so.)
#[must_use]
pub fn malformed_faults(text: &str) -> Vec<String> {
    scan(text).into_iter().filter(|(_, done)| *done).filter_map(|(c, _)| c.err().map(|m| m.0)).collect()
}

/// How many envelopes [`malformed_faults`] names.
#[must_use]
pub fn malformed_count(text: &str) -> usize {
    malformed_faults(text).len()
}

/// One envelope of `name` around `body` (a fixture builder).
#[must_use]
pub fn envelope(name: &str, body: &str) -> String {
    format!("{OPEN} name=\"{name}\">{body}{CLOSE}")
}

#[cfg(test)]
mod tests {
    //! Cases copied from the kernel's own reader (`fantastic-ai-core/src/tool_parse`
    //! `tests_grammar.rs`, `tests_malformed.rs`): what the dispatcher reads, this reads.
    use super::*;

    #[test]
    fn the_call_grammar_nests_maps_and_lists() {
        assert_eq!(xml(&json!({"a": [1, "b"], "c": {"d": true}})), "<a><item>1</item><item>b</item></a><c><d>True</d></c>");
    }
    use serde_json::json;

    fn send(inner: &str) -> String {
        envelope("send", inner)
    }

    fn routed(target: &str, payload: &str) -> String {
        send(&format!("<routing><target_id>{target}</target_id></routing><payload>{payload}</payload>"))
    }

    fn one(text: &str) -> Call {
        let c = extract_tool_calls(text);
        assert_eq!(c.len(), 1, "{c:?}");
        c.into_iter().next().unwrap()
    }

    fn refused(text: &str, needles: &[&str]) -> String {
        assert!(extract_tool_calls(text).is_empty());
        let bad = malformed_faults(text);
        assert_eq!(bad.len(), 1, "{bad:?}");
        for n in needles {
            assert!(bad[0].contains(n), "{n} not in {}", bad[0]);
        }
        bad[0].clone()
    }

    #[test]
    fn an_inline_send_lifts_its_routing_names() {
        let c = one(&send("<target_id>notes</target_id><type>read</type><path>a.txt</path>"));
        assert_eq!(c.arguments, json!({"target_id": "notes", "payload": {"type": "read", "path": "a.txt"}}));
    }

    #[test]
    fn the_routing_form_takes_the_payload_whole() {
        let c = one(&send("<routing><target_id>kernel_state</target_id><title>t</title></routing><payload><type>reflect</type><title>x</title></payload>"));
        assert_eq!(c.arguments, json!({"target_id": "kernel_state", "title": "t", "payload": {"type": "reflect", "title": "x"}}));
    }

    #[test]
    fn bytes_are_verbatim_and_a_closer_inside_them_does_not_end_the_call() {
        let c = one(&routed("f", &format!("<type>write</type>{BYTES_OPEN}a \"q\" {CLOSE} <b>{BYTES_CLOSE}")));
        assert_eq!(c.arguments["payload"]["bytes"], format!("a \"q\" {CLOSE} <b>"));
        // json-looking content rides untouched
        let c = one(&routed("notes", "<type>write</type><path>c.json</path><bytes>{\"name\": \"demo\"}\n{\"tags\": [\"a\"]}\n</bytes>"));
        assert_eq!(c.arguments["payload"]["bytes"], "{\"name\": \"demo\"}\n{\"tags\": [\"a\"]}\n");
        // a whole call quoted INSIDE a document is document, not an envelope
        let doc = "<error>emit <call name=\n\"inquiry_answer\"><answer>x</answer></call></error>\n";
        let t = routed("editor", &format!("<type>write</type><path>review.md</path><bytes>{doc}</bytes>"));
        assert_eq!(one(&t).arguments["payload"]["bytes"], doc);
        assert!(malformed_faults(&t).is_empty());
    }

    #[test]
    fn nested_lists_objects_and_leaves_are_the_text_as_written() {
        let c = one(&routed("notes", "<type>patch</type><edits><item><path>hello.py</path><hunks>2</hunks></item></edits><bytes>x</bytes>"));
        assert_eq!(c.arguments["payload"]["edits"], json!([{"path": "hello.py", "hunks": "2"}]));
        let t = routed("me", "<type>grep</type><ids><item>12</item><item>15</item></ids>");
        assert_eq!(one(&t).arguments["payload"]["ids"], json!(["12", "15"]));
        assert_eq!(one(&t.replace("<item>15</item>", "")).arguments["payload"]["ids"], json!(["12"]));
        // an object with one field is not a list
        let c = one(&routed("notes", "<type>patch</type><edit><path>a.py</path></edit>"));
        assert_eq!(c.arguments["payload"]["edit"], json!({"path": "a.py"}));
        // an `item` beside other tags is an ordinary field
        let c = one(&routed("p", "<type>buy</type><item>rocket</item>"));
        assert_eq!(c.arguments["payload"], json!({"type": "buy", "item": "rocket"}));
        let c = one(&routed("me", "<type>pull</type><offset>0</offset><length>1.5</length><checkpoint>true</checkpoint><empty></empty>"));
        assert_eq!(c.arguments["payload"], json!({"type": "pull", "offset": "0", "length": "1.5", "checkpoint": "true", "empty": ""}));
        // a numeric-looking target is the text written
        let c = one(&routed("123456789012345678901234567890", "<type>reflect</type>"));
        assert_eq!(c.arguments["target_id"], "123456789012345678901234567890");
    }

    #[test]
    fn recipients_are_their_text() {
        let c = one(&send("<routing><to>42</to></routing><payload><type>reflect</type></payload>"));
        assert_eq!(c.arguments["to"], json!(["42"]));
        assert!(c.arguments.get("target_id").is_none());
        let c = one(&send(
            "<routing><to><item>true</item><item>1e20</item><item><a>x</a></item><item><item>y</item></item></to></routing><payload><type>reflect</type></payload>",
        ));
        assert_eq!(c.arguments["to"], json!(["true", "1e20", "{\"a\":\"x\"}", "[\"y\"]"]));
        refused(&send("<routing><to></to></routing><payload><type>reflect</type></payload>"), &["a routed send names its target"]);
    }

    #[test]
    fn done_is_a_control_call_and_a_lone_close_still_ends_it() {
        let c = one(&envelope("done", ""));
        assert_eq!((c.name.as_str(), c.arguments), ("done", json!({})));
        let text = "<call name=\"done\"></call> tail </call>";
        let spans = grammar::envelopes(text);
        assert_eq!((spans.len(), spans[0].2), (1, text.find("</call>")));
    }

    #[test]
    fn an_unterminated_call_a_mention_and_a_wrapper_are_not_calls_and_not_faults() {
        let cut = format!("{OPEN} name=\"send\"><routing><target_id>notes</target_id></routing><payload><type>reflect</type>");
        assert!(extract_tool_calls(&cut).is_empty() && malformed_faults(&cut).is_empty());
        let open_doc = routed("notes", "<type>write</type><bytes>open").replace(&format!("</payload>{CLOSE}"), "");
        assert!(extract_tool_calls(&open_doc).is_empty() && malformed_faults(&open_doc).is_empty());
        let text = format!("I will emit a <call soon. {}", routed("n", "<type>reflect</type>"));
        assert_eq!((extract_tool_calls(&text).len(), malformed_faults(&text).len()), (1, 0));
        assert!(extract_tool_calls("a <caller> is not an envelope").is_empty());
        // a call inside a think is not extracted; the one after it is
        let t = format!("<think>first {}</think>then\n{}\n", routed("a", "<type>write</type>"), routed("a", "<type>patch</type>"));
        let verbs: Vec<String> = extract_tool_calls(&t).iter().map(|c| c.arguments["payload"]["type"].as_str().unwrap().to_string()).collect();
        assert_eq!(verbs, ["patch"]);
    }

    #[test]
    fn a_fragment_before_and_a_fence_after_leave_the_calls_dispatchable() {
        let text = format!(
            "<invoke name=\"x\"></invoke>\n{}\n{}\n```\n",
            routed("exec", "<type>tail</type><text>go</text>"),
            envelope("done", "")
        );
        let calls = extract_tool_calls(&text);
        assert_eq!(calls.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["send", "done"]);
        assert!(malformed_faults(&text).is_empty());
    }

    #[test]
    fn nothing_is_repaired_and_the_fault_is_named() {
        refused(
            &routed("notes", &format!("<type>write</type><path>a.md</path>{BYTES_OPEN}first {BYTES_CLOSE} no\nreal end{BYTES_CLOSE}")),
            &["text after the last tag", "no"],
        );
        refused(&routed("notes", "<type>write<path>a</path>"), &["`<type>` opened and never closed"]);
        refused(&routed("n", "<path>a</path><path>b</path>"), &["duplicate `<path>`", "<path><item>"]);
        refused(&send("<routing><target_id>n</target_id></routing> stray words <payload><type>x</type></payload>"), &["text outside a tag"]);
        refused(&send("<routing><reply_to>self</reply_to></routing><payload><type>reflect</type></payload>"), &["a routed send names its target"]);
        refused(&send("<target_id>n</target_id><oops>1</oops><oops>2</oops>"), &["duplicate `<oops>`"]);
        refused(&send("<type>reflect</type>"), &["a send names its target"]);
        refused(&format!("{OPEN} name=\"send\" id=\"7\">{CLOSE}"), &["the call head must be exactly `name=\"<tool>\"`"]);
        refused(&envelope("write", "<x>1</x>"), &["`write` is not a tool", "the tools are send, done, await, inquiry_answer"]);
        refused(&send("<routing><oops>1</oops></routing><payload></payload>"), &["not a routing field"]);
        refused(&send("<routing><target_id>n</target_id></routing><extra>1</extra>"), &["beside `<routing>`"]);
        // two broken envelopes are two faults, in order
        let two = format!("{}\n{}", send("<routing><reply_to>self</reply_to></routing><payload><type>reflect</type></payload>"), envelope("nope", "<target_id>n</target_id>"));
        let faults = malformed_faults(&two);
        assert_eq!(faults.len(), 2);
        assert!(faults[0].contains("names its target") && faults[1].contains("`nope` is not a tool"));
    }

    #[test]
    fn a_call_renders_to_a_stable_signature() {
        let c = one(&send("<target_id>notes</target_id><type>read</type><path>a.txt</path>"));
        assert_eq!(
            render_call(&c.name, &c.arguments),
            "<call name=\"send\">\n<target_id>notes</target_id>\n<type>read</type>\n<path>a.txt</path>\n</call>"
        );
        // a payload carrying a routing name can only be written in the routing form
        let c = one(&routed("p", "<type>x</type><id>7</id>"));
        assert!(render_call(&c.name, &c.arguments).contains("<routing><target_id>p</target_id>\n</routing>"));
    }
}
