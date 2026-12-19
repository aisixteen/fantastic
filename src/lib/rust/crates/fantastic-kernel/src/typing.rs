//! THE PARSER'S TEXT READER — where a text surface (a model's `<k>v</k>`, an operator's
//! `k=v`) becomes the value the verb's schema declares. The surface has only text; the
//! declaration says what each argument is, so the reader produces exactly that type or
//! REFUSES the call by argument name: a `limit` of `7` is the integer 7, a `path` of
//! `007` is the text `007`, a `limit` of `many` is a refusal. There is no guessing and no
//! second try — the agent's entry ([`crate::verbs::Parse`]) takes only declared types.

use crate::kernel::Kernel;
use crate::verbs::{rows, Verb};
use serde_json::{Map, Number, Value};
use std::sync::Arc;

/// What a schema's value kinds are, anyOf/oneOf/type-arrays flattened. Empty: any.
fn kinds(schema: &Value) -> Vec<&str> {
    let mut out = Vec::new();
    if let Some(Value::Array(vals)) = schema.get("enum") {
        if vals.iter().any(Value::is_string) {
            out.push("string");
        }
        return out;
    }
    match schema.get("type") {
        Some(Value::String(t)) => out.push(t.as_str()),
        Some(Value::Array(ts)) => out.extend(ts.iter().filter_map(Value::as_str)),
        _ => {}
    }
    for key in ["anyOf", "oneOf"] {
        if let Some(Value::Array(alts)) = schema.get(key) {
            for a in alts {
                out.extend(kinds(a));
            }
        }
    }
    out
}

/// The text `s` as the value the schema declares: text stays text where the schema
/// takes text (or states nothing), a number or boolean is read where it declares one.
/// `Err(want)` names the declared kind the text is not.
fn read(schema: &Value, s: &str) -> Result<Value, String> {
    let ks = kinds(schema);
    // A field taking both an integer and text reads an all-digits text as the integer
    // (an id); a name of only digits is written as a JSON string on the wire.
    if ks.contains(&"integer") && ks.contains(&"string") && is_integer(s.trim()) {
        if let Ok(n) = serde_json::from_str::<Number>(s.trim()) {
            return Ok(Value::Number(n));
        }
    }
    if ks.is_empty() || takes_text(schema, s) {
        return Ok(Value::String(s.to_string()));
    }
    let t = s.trim();
    // the notation's null is the empty tag (as a reply renders it): null where the
    // schema allows null and takes no text
    if t.is_empty() && ks.contains(&"null") {
        return Ok(Value::Null);
    }
    if ks.contains(&"boolean") {
        match t {
            "true" => return Ok(Value::Bool(true)),
            "false" => return Ok(Value::Bool(false)),
            _ => {}
        }
    }
    if ks.contains(&"integer") && is_integer(t) {
        // exact digits, any width (the workspace keeps big integers whole)
        if let Ok(n) = serde_json::from_str::<Number>(t) {
            return Ok(Value::Number(n));
        }
    }
    if ks.contains(&"number") {
        if is_integer(t) {
            if let Ok(n) = serde_json::from_str::<Number>(t) {
                return Ok(Value::Number(n));
            }
        }
        if let Some(n) = t.parse::<f64>().ok().and_then(Number::from_f64) {
            return Ok(Value::Number(n));
        }
    }
    Err(crate::verbs::either(&ks))
}

/// Whether some string alternative of `schema` accepts `s`: a string schema with no
/// `enum`, or an `enum` that lists it (searched through `type`/`anyOf`/`oneOf`).
fn takes_text(schema: &Value, s: &str) -> bool {
    if let Some(Value::Array(vals)) = schema.get("enum") {
        return vals.iter().any(|v| v.as_str() == Some(s));
    }
    let typed = match schema.get("type") {
        Some(Value::String(t)) => t == "string",
        Some(Value::Array(ts)) => ts.iter().any(|t| t.as_str() == Some("string")),
        _ => false,
    };
    typed
        || ["anyOf", "oneOf"].iter().any(|key| {
            schema
                .get(key)
                .and_then(Value::as_array)
                .is_some_and(|alts| alts.iter().any(|a| takes_text(a, s)))
        })
}

fn is_integer(t: &str) -> bool {
    let digits = t.strip_prefix('-').unwrap_or(t);
    !digits.is_empty()
        && digits.bytes().all(|b| b.is_ascii_digit())
        && (digits == "0" || !digits.starts_with('0'))
}

/// `v`, a value the text surface produced for the argument `name`, read by `schema`:
/// leaves by [`read`], a list by its `items`, an object by its `properties`.
fn read_value(verb: &str, name: &str, schema: &Value, v: &Value) -> Result<Value, Value> {
    match v {
        Value::String(s) => read(schema, s).map_err(|want| crate::refusal::bad(verb, name, &want)),
        Value::Array(items) => {
            let it = schema.get("items").cloned().unwrap_or(Value::Null);
            items
                .iter()
                .map(|x| read_value(verb, name, &it, x))
                .collect::<Result<Vec<_>, _>>()
                .map(Value::Array)
        }
        Value::Object(m) => {
            let props = schema.get("properties").and_then(Value::as_object);
            let mut out = Map::new();
            for (k, x) in m {
                let p = props.and_then(|p| p.get(k)).cloned().unwrap_or(Value::Null);
                out.insert(k.clone(), read_value(verb, k, &p, x)?);
            }
            Ok(Value::Object(out))
        }
        other => Ok(other.clone()),
    }
}

/// One `k=v` an OPERATOR typed, as the value the argument's schema declares: a JSON
/// literal where it declares a list or an object (or declares nothing: any), else the
/// [`read`] text.
fn operator_text(verb: &str, name: &str, schema: &Value, text: &str) -> Result<Value, Value> {
    let ks = kinds(schema);
    let wants = |k: &str| ks.contains(&k);
    // An argument the schema leaves untyped (`any`) takes any value: an operator's JSON
    // literal (object or list) is that value; anything else is the text as typed.
    if ks.is_empty() && schema.is_object() {
        let literal = (text.starts_with('{') && text.ends_with('}'))
            || (text.starts_with('[') && text.ends_with(']'));
        if literal {
            if let Ok(parsed) = serde_json::from_str::<Value>(text) {
                return Ok(parsed);
            }
        }
        return Ok(Value::String(text.to_string()));
    }
    if (wants("object") && !wants("string")) || (wants("array") && !wants("string")) {
        let parsed = serde_json::from_str::<Value>(text)
            .map_err(|_| crate::refusal::bad(verb, name, &crate::verbs::either(&ks)))?;
        return read_value(verb, name, schema, &parsed);
    }
    read_value(verb, name, schema, &Value::String(text.to_string()))
}

/// The schema of the verb `verb` of `target`, as an object schema: its `properties` are
/// the verb's declared arguments (the agent's bundle's builtin and dynamic verbs, the
/// verbs every agent answers, the kernel's own on the root) and — for `create_agent` and
/// `update_agent`, whose further arguments are fields of a RECORD — the fields of the
/// record of the agent the call concerns (`handler_module` at create, `id` at
/// update), read from `args`. `None` when the agent or the verb is not declared here (a
/// peer's agent): nothing is typed, and the target's own entry judges the call.
#[must_use]
pub fn verb_schema(
    kernel: &Arc<Kernel>,
    target: &str,
    verb: &str,
    args: &Map<String, Value>,
) -> Option<Value> {
    let agent = kernel.resolve_target(target)?;
    let bundle = agent
        .handler_module
        .as_deref()
        .and_then(|hm| kernel.bundles.get(hm));
    let dynamic = bundle
        .as_ref()
        .map(|b| b.dynamic_verbs(&agent, kernel))
        .unwrap_or_default();
    let mut lists: Vec<&[Verb]> = Vec::new();
    if agent.parent_id.is_none() {
        lists.push(crate::declared::kernel::VERBS);
    }
    if let Some(b) = bundle.as_ref() {
        lists.push(b.verbs());
    }
    lists.push(crate::declared::common::VERBS);
    let mut schema = rows(&lists, &dynamic)
        .into_iter()
        .find(|r| r.name == verb)
        .map(|r| r.schema.clone())?;
    if agent.parent_id.is_none() {
        let kind = match verb {
            "create_agent" => args
                .get("handler_module")
                .and_then(Value::as_str)
                .and_then(|hm| kernel.bundles.get(hm)),
            "update_agent" => args
                .get("id")
                .and_then(Value::as_str)
                .and_then(|id| kernel.resolve_target(id))
                .and_then(|a| {
                    a.handler_module
                        .as_deref()
                        .and_then(|hm| kernel.bundles.get(hm))
                }),
            _ => None,
        };
        let mut record_props = Map::new();
        for decl in [
            Some(&crate::declared::record::RECORD),
            kind.as_ref().map(|b| b.record()),
        ]
        .into_iter()
        .flatten()
        {
            if let Some(Value::Object(p)) = decl.schema().get("properties") {
                record_props.extend(p.clone());
            }
        }
        // the verb's own arguments win: `meta` (an object, carried to the parent) is
        // never typed as a record field of the same name
        if let Some(Value::Object(own)) = schema.get_mut("properties") {
            for (k, v) in record_props {
                own.entry(k).or_insert(v);
            }
        } else if !record_props.is_empty() {
            schema["properties"] = Value::Object(record_props);
        }
    }
    Some(schema)
}

/// The payload of a call to `target`, its values read by the schema of the verb it
/// names: this kernel's own declaration, else `remote` — the one a CONNECTED kernel's
/// `reflect` gave for an agent there ([`remote_schema`], asked before). A target or
/// verb declared by neither leaves the text as written. `Err` is the refusal naming
/// the argument that is not what its declaration asks for.
pub fn payload(
    kernel: &Arc<Kernel>,
    target: &str,
    payload: &mut Map<String, Value>,
    remote: Option<&Value>,
) -> Result<(), Value> {
    let Some(verb) = payload
        .get("type")
        .and_then(Value::as_str)
        .map(str::to_string)
    else {
        return Ok(());
    };
    let args: Map<String, Value> = payload
        .iter()
        .filter(|(k, _)| k.as_str() != "type")
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let Some(schema) = verb_schema(kernel, target, &verb, &args).or_else(|| remote.cloned()) else {
        return Ok(());
    };
    if let Value::Object(done) = read_value(&verb, "", &schema, &Value::Object(args))? {
        for (k, v) in done {
            payload.insert(k, v);
        }
    }
    Ok(())
}

/// Does reading a call to `target` of `verb` take a peer's schema: is `target` an
/// agent on a CONNECTED kernel (`<guid>|<agent id>`, a page's view) that this kernel
/// does not declare itself?
#[must_use]
pub fn needs_remote_schema(kernel: &Arc<Kernel>, target: &str, verb: &str) -> bool {
    target.contains('|') && verb_schema(kernel, target, verb, &Map::new()).is_none()
}

/// The schema of `verb` on an agent of a CONNECTED kernel (`<guid>|<agent id>`): the
/// one that kernel's `reflect` gives with `verb` and `part: schema` (#719), asked as a
/// call to the peer (#795): `then` gets it when the peer answers (`None` when it
/// declares none, refuses, or disconnected first), run as a message to the asker (its
/// identity, captured here). Nothing waits for it.
pub async fn remote_schema<F, Fut>(kernel: &Arc<Kernel>, target: &str, verb: &str, then: F)
where
    F: FnOnce(Option<Value>) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let v = verb.to_string();
    let who = crate::tasks::Inherited::capture();
    crate::docs::remote_docs(
        kernel,
        target,
        None,
        Some(verb),
        Some(crate::declared::Part::Schema),
        move |docs| {
            let schema = docs.get("schemas").and_then(|s| s.get(&v)).cloned();
            tokio::spawn(who.scope(then(schema)));
        },
    )
    .await;
}

/// A routing field of a call (not an argument of its verb) read as `kind`
/// (`"number"` or `"integer"`).
pub fn routing(name: &str, kind: &str, v: &Value) -> Result<Value, Value> {
    read_value("send", name, &serde_json::json!({ "type": kind }), v)
}

/// The payload of a one-shot call an OPERATOR typed as `k=v` pairs: each value is read as
/// its argument's declaration asks ([`operator_text`]); an agent or verb not declared
/// here (a one-shot kernel has no peers) leaves the text as written. `Err` names the
/// argument that is not its type.
pub fn operator_payload(
    kernel: &Arc<Kernel>,
    target: &str,
    verb: &str,
    pairs: &[(String, String)],
) -> Result<Map<String, Value>, Value> {
    let text: Map<String, Value> = pairs
        .iter()
        .map(|(k, v)| (k.clone(), Value::String(v.clone())))
        .collect();
    let schema = verb_schema(kernel, target, verb, &text);
    let mut out = Map::new();
    out.insert("type".to_string(), Value::String(verb.to_string()));
    for (k, v) in pairs {
        let prop = schema
            .as_ref()
            .and_then(|s| s.get("properties"))
            .and_then(|p| p.get(k))
            .cloned()
            .unwrap_or(Value::Null);
        out.insert(k.clone(), operator_text(verb, k, &prop, v)?);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn union_text_goes_to_the_alternative_that_accepts_it() {
        let shell = json!({"anyOf": [{"type": "boolean"}, {"type": "string", "enum": ["login"]}]});
        assert_eq!(read(&shell, "false"), Ok(json!(false)));
        assert_eq!(read(&shell, "true"), Ok(json!(true)));
        assert_eq!(read(&shell, "login"), Ok(json!("login")));
        assert!(read(&shell, "other").is_err());
        assert_eq!(
            read(&json!({"type": "string"}), "false"),
            Ok(json!("false"))
        );
    }

    #[test]
    fn digits_for_an_id_or_name_field_read_as_the_integer_id() {
        let id_or_name = json!({"anyOf": [{"type": "integer"}, {"type": "string"}]});
        assert_eq!(read(&id_or_name, "106"), Ok(json!(106)));
        assert_eq!(read(&id_or_name, "lead"), Ok(json!("lead")));
        assert_eq!(read(&id_or_name, "007"), Ok(json!("007")));
    }

    #[test]
    fn text_becomes_the_type_the_schema_states() {
        let schema = json!({"properties": {
            "limit": {"type": ["integer", "null"]},
            "ratio": {"type": "number"},
            "force": {"type": "boolean"},
            "path": {"type": "string"},
            "ids": {"type": "array", "items": {"type": "integer"}},
        }});
        let args = json!({"limit": "7", "ratio": "1.5", "force": "true", "path": "007",
                          "ids": ["1", "2"]});
        assert_eq!(
            read_value("v", "", &schema, &args).unwrap(),
            json!({"limit": 7, "ratio": 1.5, "force": true, "path": "007", "ids": [1, 2]})
        );
    }

    #[test]
    fn an_empty_text_is_null_only_where_the_schema_allows_null_and_takes_no_text() {
        let nullable = json!({"type": ["object", "null"]});
        assert_eq!(read(&nullable, ""), Ok(Value::Null));
        assert_eq!(
            read(&json!({"type": ["integer", "null"]}), " "),
            Ok(Value::Null)
        );
        // text first: a nullable text field keeps the empty text
        assert_eq!(
            read(&json!({"type": ["string", "null"]}), ""),
            Ok(json!(""))
        );
        // no null in the schema: refused as before
        assert!(read(&json!({"type": "object"}), "").is_err());
        assert!(read(&json!({"type": "integer"}), "").is_err());
        // a null value passes through the reader unchanged
        assert_eq!(
            read_value("v", "a", &nullable, &Value::Null),
            Ok(Value::Null)
        );
    }

    #[test]
    fn text_that_is_not_the_type_is_refused_by_argument_name() {
        let schema =
            json!({"properties": {"limit": {"type": "integer"}, "force": {"type": "boolean"}}});
        let e = read_value("v", "", &schema, &json!({"limit": "many"})).unwrap_err();
        assert_eq!(e["arg"], json!("limit"));
        assert_eq!(e["reason"], json!("bad_arg"));
        assert!(read_value("v", "", &schema, &json!({"force": "True"})).is_err());
        // a leading zero is not an integer's spelling; an enum of text stays text
        let schema =
            json!({"properties": {"n": {"type": "integer"}, "tier": {"enum": ["1", "2"]}}});
        assert!(read_value("v", "", &schema, &json!({"n": "007"})).is_err());
        assert_eq!(
            read_value("v", "", &schema, &json!({"tier": "1"})).unwrap(),
            json!({"tier": "1"})
        );
    }

    #[tokio::test]
    async fn the_kernels_own_verbs_are_typed_by_their_declarations_on_the_root() {
        use crate::{Agent, AgentId};
        let mut kernel = Kernel::new();
        crate::test_support::register_root_loader(&mut kernel.bundles);
        crate::test_support::register_fake_store(
            &mut kernel.bundles,
            std::path::Path::new("/nowhere"),
        );
        let kernel = Arc::new(kernel);
        let root = Agent::new(
            AgentId::from("kernel_state"),
            Some("kernel_state.tools".to_string()),
            None,
            Map::new(),
            std::path::PathBuf::new(),
            false,
        );
        kernel.register(Arc::clone(&root));
        kernel.set_root(root);
        let pairs = |kv: &[(&str, &str)]| -> Vec<(String, String)> {
            kv.iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect()
        };
        // an integer where `ps` declares one, text where `reflect` declares text
        let p = operator_payload(&kernel, "kernel", "ps", &pairs(&[("limit", "7")])).unwrap();
        assert_eq!(p["limit"], json!(7));
        let p = operator_payload(&kernel, "kernel", "reflect", &pairs(&[("verb", "7")])).unwrap();
        assert_eq!(p["verb"], json!("7"));
        // a list only where the declaration names one: the fields of the record a create
        // or update concerns are typed by ITS declaration
        let p = operator_payload(
            &kernel,
            "kernel",
            "create_agent",
            &pairs(&[
                ("handler_module", "file_bridge.tools"),
                ("allow", r#"["."]"#),
                ("root", "12"),
            ]),
        )
        .unwrap();
        assert_eq!(p["allow"], json!(["."]));
        assert_eq!(p["root"], json!("12"));
        let p = operator_payload(
            &kernel,
            "kernel",
            "update_agent",
            &pairs(&[("id", "kernel_state"), ("delete_lock", "true")]),
        )
        .unwrap();
        assert_eq!(p["delete_lock"], json!(true));
        // `meta` is the CRUD calls' own argument, an object, never a record field
        for (verb, first) in [
            ("create_agent", ("handler_module", "file_bridge.tools")),
            ("update_agent", ("id", "kernel_state")),
            ("delete_agent", ("id", "kernel_state")),
        ] {
            let p = operator_payload(
                &kernel,
                "kernel",
                verb,
                &pairs(&[first, ("meta", r#"{"x":1}"#)]),
            )
            .unwrap();
            assert_eq!(p["meta"], json!({"x": 1}), "{verb}");
        }
        // a verb the agent does not declare types nothing
        let p = operator_payload(&kernel, "kernel", "make_tea", &pairs(&[("limit", "7")])).unwrap();
        assert_eq!(p["limit"], json!("7"));
        let p = operator_payload(&kernel, "nobody", "ps", &pairs(&[("limit", "7")])).unwrap();
        assert_eq!(p["limit"], json!("7"));
    }

    #[test]
    fn an_operators_text_is_json_only_where_the_schema_asks_for_a_list_or_object() {
        let list = json!({"type": "array", "items": {"type": "integer"}});
        assert_eq!(
            operator_text("v", "a", &list, "[1,2]").unwrap(),
            json!([1, 2])
        );
        assert!(operator_text("v", "a", &list, "one").is_err());
        let text = json!({"type": "string"});
        assert_eq!(
            operator_text("v", "a", &text, "[1,2]").unwrap(),
            json!("[1,2]")
        );
        assert_eq!(
            operator_text("v", "a", &json!({"type": "integer"}), "42").unwrap(),
            json!(42)
        );
        assert_eq!(
            operator_text("v", "a", &json!({"type": "boolean"}), "true").unwrap(),
            json!(true)
        );
        assert_eq!(
            operator_text("v", "a", &Value::Null, "42").unwrap(),
            json!("42")
        );
        // undeclared stays text; declared-untyped (`any`) takes a JSON literal
        assert_eq!(
            operator_text("v", "a", &Value::Null, "{\"a\":1}").unwrap(),
            json!("{\"a\":1}")
        );
        let any = json!({"description": "anything"});
        assert_eq!(
            operator_text("v", "a", &any, "{\"a\":1}").unwrap(),
            json!({"a": 1})
        );
        assert_eq!(operator_text("v", "a", &any, "x{").unwrap(), json!("x{"));
    }
}
