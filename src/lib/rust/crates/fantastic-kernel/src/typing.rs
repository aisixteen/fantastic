//! THE PARSER'S TEXT READER — how a value that came as text (a model's
//! `<parameter name="k">v</parameter>`, an operator's `k=v`) becomes the value its
//! declaration states. It is a step of the ONE entry every agent's call and record go
//! through ([`crate::verbs::check`], [`crate::verbs::check_record`]), so every agent has
//! it and none has its own. A value that fits its declaration is not touched; a text
//! where the declaration takes no such text is read as the declared type: a `limit` of
//! `7` is the integer 7, a `path` of `007` is the text `007`, a list or an object that
//! came as its JSON text is that list or object. A text that does not read stays as it
//! is, and the check that follows refuses it by its path. There is no guessing and no
//! second try.

use crate::kernel::Kernel;
use crate::verbs::{rows, Verb};
use serde_json::{Map, Number, Value};
use std::borrow::Cow;
use std::sync::Arc;

/// How many `$ref`s and `allOf`s are followed one inside the other: a declaration that
/// points at itself ends here.
const DEEP: usize = 32;

/// `schema` as one object of keywords: a `$ref` into `root` followed, the parts of an
/// `allOf` laid together (the first that says a keyword keeps it; fields and required
/// names are joined). Borrowed when it has neither.
pub(crate) fn whole<'a>(schema: &'a Value, root: &Value) -> Cow<'a, Value> {
    let plain = schema
        .as_object()
        .is_none_or(|o| !o.contains_key("$ref") && !o.contains_key("allOf"));
    if plain {
        return Cow::Borrowed(schema);
    }
    let mut out = Map::new();
    lay(&mut out, schema, root, DEEP);
    Cow::Owned(Value::Object(out))
}

fn lay(out: &mut Map<String, Value>, schema: &Value, root: &Value, left: usize) {
    let (Some(o), Some(left)) = (schema.as_object(), left.checked_sub(1)) else {
        return;
    };
    for (k, v) in o {
        match (k.as_str(), v) {
            ("$ref" | "allOf", _) => {}
            ("properties", Value::Object(more)) => {
                if let Value::Object(fields) = out
                    .entry("properties")
                    .or_insert_with(|| Value::Object(Map::new()))
                {
                    for (name, p) in more {
                        fields.entry(name).or_insert_with(|| p.clone());
                    }
                }
            }
            ("required", Value::Array(more)) => {
                if let Value::Array(names) = out
                    .entry("required")
                    .or_insert_with(|| Value::Array(vec![]))
                {
                    names.extend(more.iter().cloned());
                }
            }
            _ => {
                out.entry(k).or_insert_with(|| v.clone());
            }
        }
    }
    let target = o
        .get("$ref")
        .and_then(Value::as_str)
        .and_then(|r| r.strip_prefix('#'))
        .and_then(|path| root.pointer(path));
    let parts = o.get("allOf").and_then(Value::as_array);
    for part in target.into_iter().chain(parts.into_iter().flatten()) {
        lay(out, part, root, left);
    }
}

/// The alternatives a schema offers, each one kind of value: the schema itself, or the
/// ones of its `anyOf`/`oneOf`, theirs included. An `anyOf` whose entries only name
/// required fields is a rule of the object, not alternatives.
pub(crate) fn leaves<'a>(schema: &'a Value, root: &Value) -> Vec<Cow<'a, Value>> {
    let mut out = Vec::new();
    gather(whole(schema, root), root, DEEP, &mut out);
    out
}

fn gather<'a>(schema: Cow<'a, Value>, root: &Value, left: usize, out: &mut Vec<Cow<'a, Value>>) {
    let key = ["anyOf", "oneOf"].into_iter().find(|key| {
        schema
            .get(key)
            .and_then(Value::as_array)
            .is_some_and(|alts| alts.iter().any(|a| says_a_kind(&whole(a, root))))
    });
    let (Some(key), Some(left)) = (key, left.checked_sub(1)) else {
        out.push(schema);
        return;
    };
    // what the schema says beside its alternatives holds for each of them
    let mut beside = schema.as_object().cloned().unwrap_or_default();
    beside.shift_remove(key);
    let beside = says_a_kind(&Value::Object(beside.clone())).then_some(beside);
    match (schema, beside) {
        (Cow::Borrowed(s), None) => {
            for alt in s[key].as_array().into_iter().flatten() {
                gather(whole(alt, root), root, left, out);
            }
        }
        (s, beside) => {
            let beside = Value::Object(beside.unwrap_or_default());
            for alt in s[key].as_array().into_iter().flatten() {
                let mut one = Map::new();
                lay(&mut one, alt, root, DEEP);
                lay(&mut one, &beside, root, DEEP);
                gather(Cow::Owned(Value::Object(one)), root, left, out);
            }
        }
    }
}

/// Does the schema say what kind of value it is (not only a rule over one)?
fn says_a_kind(schema: &Value) -> bool {
    [
        "type",
        "enum",
        "const",
        "anyOf",
        "oneOf",
        "properties",
        "items",
    ]
    .iter()
    .any(|k| schema.get(k).is_some())
}

/// The kinds of value an alternative takes, as declared: its `type`, or what its other
/// words say of it. Empty: any.
pub(crate) fn kinds(leaf: &Value) -> Vec<&str> {
    match leaf.get("type") {
        Some(Value::String(t)) => vec![t.as_str()],
        Some(Value::Array(ts)) => ts.iter().filter_map(Value::as_str).collect(),
        _ if leaf.get("properties").is_some() => vec!["object"],
        _ if leaf.get("items").is_some() => vec!["array"],
        _ => Vec::new(),
    }
}

/// The words an alternative is one of (`enum`, `const`), when it lists them.
pub(crate) fn words(leaf: &Value) -> Option<&[Value]> {
    match (leaf.get("enum"), leaf.get("const")) {
        (Some(Value::Array(vals)), _) => Some(vals),
        (_, Some(one)) => Some(std::slice::from_ref(one)),
        _ => None,
    }
}

/// Does the alternative take `null`?
pub(crate) fn takes_null(leaf: &Value) -> bool {
    match words(leaf) {
        Some(words) => words.contains(&Value::Null),
        None => kinds(leaf).contains(&"null"),
    }
}

/// Does the alternative take the text `s` as it is written?
pub(crate) fn takes_text(leaf: &Value, s: &str) -> bool {
    match words(leaf) {
        Some(words) => words.iter().any(|w| w.as_str() == Some(s)),
        None => {
            let kinds = kinds(leaf);
            kinds.is_empty() || kinds.contains(&"string")
        }
    }
}

/// Every integer of `v` must fit int64 and every other number must be finite: what every
/// runtime can hold.
///
/// # Errors
/// The number that no runtime holds, by its digits.
pub fn strict_numbers(v: &Value) -> Result<(), String> {
    match v {
        Value::Number(n) => {
            let digits = n.as_str();
            if digits.contains(['.', 'e', 'E']) {
                if !digits.parse::<f64>().is_ok_and(f64::is_finite) {
                    return Err(crate::refusal::text(
                        "number.overflows",
                        &[("digits", digits)],
                    ));
                }
            } else if n.as_i64().is_none() {
                return Err(crate::refusal::text(
                    "number.outside_int64",
                    &[("digits", digits)],
                ));
            }
            Ok(())
        }
        Value::Array(items) => items.iter().try_for_each(strict_numbers),
        Value::Object(m) => m.values().try_for_each(strict_numbers),
        _ => Ok(()),
    }
}

/// The JSON text `t` as the `array` or `object` (`kind`) it holds; `None` when it holds none,
/// or a number no runtime holds ([`strict_numbers`], as for JSON off the wire).
fn from_json(kind: &str, t: &str) -> Option<Value> {
    let v: Value = serde_json::from_str(t).ok()?;
    let held = match kind {
        "array" => v.is_array(),
        _ => v.is_object(),
    };
    (held && strict_numbers(&v).is_ok()).then_some(v)
}

/// An object that came as its JSON text, made the object; any other value stays as it is.
/// For what takes a whole call before a declaration reads it (a frame, a model's answer,
/// the command line): a client that wrote its JSON twice is read as one that did not.
pub fn object_from_text(v: &mut Value) {
    if let Some(read) = v.as_str().and_then(|t| from_json("object", t.trim())) {
        *v = read;
    }
}

/// The text `t` (outer white space off) as a value of the alternative, when it reads as
/// one: a listed word, `true`/`false`, a number, the JSON text of a list or an object;
/// the empty text as the empty list or object.
pub(crate) fn from_text(leaf: &Value, t: &str) -> Option<Value> {
    if let Some(words) = words(leaf) {
        return words
            .iter()
            .find(|w| match w {
                Value::String(w) => w == t,
                Value::Null => false,
                other => other.to_string() == t,
            })
            .cloned();
    }
    kinds(leaf).into_iter().find_map(|kind| match kind {
        "boolean" => match t {
            "true" => Some(Value::Bool(true)),
            "false" => Some(Value::Bool(false)),
            _ => None,
        },
        "integer" => integer(t),
        "number" => integer(t).or_else(|| {
            // the text is a number as JSON writes one (no `inf`, `NaN`, `+5`, `.5`)
            serde_json::from_str::<Number>(t).ok()?;
            let n = t.parse::<f64>().ok().and_then(Number::from_f64)?;
            Some(Value::Number(n))
        }),
        "array" if t.is_empty() => Some(Value::Array(Vec::new())),
        "object" if t.is_empty() => Some(Value::Object(Map::new())),
        "array" | "object" => from_json(kind, t),
        _ => None,
    })
}

/// The integer a text of digits is: a `-` before it, no leading zero, any width (its
/// digits are kept whole).
pub(crate) fn integer(t: &str) -> Option<Value> {
    let digits = t.strip_prefix('-').unwrap_or(t);
    let spelled = !digits.is_empty()
        && digits.bytes().all(|b| b.is_ascii_digit())
        && (digits == "0" || !digits.starts_with('0'));
    spelled
        .then(|| serde_json::from_str::<Number>(t).ok())
        .flatten()
        .map(Value::Number)
}

/// The text `s` read by `schema`; `None` when it stays as it is: the declaration takes
/// it, or it reads as none of the declared types. The empty text is `null` where the
/// declaration takes `null` and nothing the empty text reads as.
fn read_text(schema: &Value, root: &Value, s: &str) -> Option<Value> {
    let leaves = leaves(schema, root);
    if leaves.iter().any(|l| takes_text(l, s)) {
        return None;
    }
    let t = s.trim();
    let got = leaves.iter().find_map(|l| from_text(l, t)).or_else(|| {
        (t.is_empty() && leaves.iter().any(|l| takes_null(l))).then_some(Value::Null)
    })?;
    // what stands in a list or an object is read by its own declaration
    Some(read(schema, root, &got).unwrap_or(got))
}

/// `v` read by `schema`, a part of `root`; `None` when nothing in it changes.
fn read(schema: &Value, root: &Value, v: &Value) -> Option<Value> {
    match v {
        Value::String(s) => read_text(schema, root, s),
        Value::Array(items) => read_items(&*list_of(schema, root, items)?, root, items),
        Value::Object(m) => {
            read_object(&*shape_of(schema, root, m)?, root, m, false).map(Value::Object)
        }
        _ => None,
    }
}

fn read_items(list: &Value, root: &Value, items: &[Value]) -> Option<Value> {
    let mut out: Option<Vec<Value>> = None;
    for (i, x) in items.iter().enumerate() {
        if let Some(new) = item_of(list, i).and_then(|item| read(item, root, x)) {
            out.get_or_insert_with(|| items.to_vec())[i] = new;
        }
    }
    out.map(Value::Array)
}

/// The object `m` as the schema `schema` declares it, its texts read: for a bundle that
/// takes part of its declaration from an object another agent's verb leaves free (a
/// canvas, the place in a child's `meta`). What does not read stays as it is.
#[must_use]
pub fn read_map<'a>(schema: &Value, m: &'a Map<String, Value>) -> Cow<'a, Map<String, Value>> {
    read_object(&whole(schema, schema), schema, m, false).map_or(Cow::Borrowed(m), Cow::Owned)
}

/// The fields of `m` read by the object schema `schema` ([`whole`]): a named field by
/// its own declaration, any other by the value declaration of a map. `call`: `m` is a
/// payload, whose `type` is its verb. `None` when nothing changes.
pub(crate) fn read_object(
    schema: &Value,
    root: &Value,
    m: &Map<String, Value>,
    call: bool,
) -> Option<Map<String, Value>> {
    let props = schema.get("properties").and_then(Value::as_object);
    let rest = schema
        .get("additionalProperties")
        .filter(|rest| rest.is_object());
    let mut out: Option<Map<String, Value>> = None;
    for (k, v) in m.iter().filter(|(k, _)| !(call && *k == "type")) {
        let Some(p) = props.and_then(|p| p.get(k)).or(rest) else {
            continue;
        };
        if let Some(new) = read(p, root, v) {
            out.get_or_insert_with(|| m.clone()).insert(k.clone(), new);
        }
    }
    out
}

/// The declaration of the item at `i` of a list: every item's, or the one at that
/// place when they are declared by place.
pub(crate) fn item_of(list: &Value, i: usize) -> Option<&Value> {
    let by_place = |key| list.get(key).and_then(Value::as_array);
    match by_place("prefixItems").or_else(|| by_place("items")) {
        Some(places) => places
            .get(i)
            .or_else(|| list.get("additionalItems"))
            .or_else(|| list.get("items").filter(|rest| rest.is_object())),
        None => list.get("items"),
    }
}

/// The list alternative `items` is of: one it fits as it is, else one it fits when read,
/// else the first.
pub(crate) fn list_of<'a>(
    schema: &'a Value,
    root: &Value,
    items: &[Value],
) -> Option<Cow<'a, Value>> {
    let mut lists = leaves(schema, root);
    lists.retain(|l| kinds(l).contains(&"array"));
    if lists.len() > 1 {
        let given = Value::Array(items.to_vec());
        let fits = |l: &Cow<'_, Value>, v: &Value| crate::verbs::fits(l, root, v);
        let at = lists.iter().position(|l| fits(l, &given)).or_else(|| {
            lists
                .iter()
                .position(|l| read_items(l, root, items).is_some_and(|read| fits(l, &read)))
        });
        lists.swap(0, at.unwrap_or(0));
    }
    lists.into_iter().next()
}

/// Is this alternative an object with declared fields, required ones or a map value (so
/// its fields are judged by name, not just "is an object")?
pub(crate) fn is_shape(leaf: &Value) -> bool {
    kinds(leaf).contains(&"object")
        && (leaf.get("properties").is_some()
            || leaf.get("required").is_some()
            || leaf
                .get("additionalProperties")
                .is_some_and(Value::is_object))
}

/// How far `m` gives the fields `shape` requires: one more than their number when it
/// gives all of them, else 0.
pub(crate) fn gives(shape: &Value, m: &Map<String, Value>) -> usize {
    let required: Vec<&str> = shape
        .get("required")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if required.iter().all(|f| m.contains_key(*f)) {
        required.len() + 1
    } else {
        0
    }
}

/// The object alternative `m` is of: one it fits, read, else the one whose required
/// fields it gives (the one that names most of them), else the first.
pub(crate) fn shape_of<'a>(
    schema: &'a Value,
    root: &Value,
    m: &Map<String, Value>,
) -> Option<Cow<'a, Value>> {
    let mut shapes = leaves(schema, root);
    shapes.retain(|l| is_shape(l));
    if shapes.len() > 1 {
        let fits = |l: &Cow<'_, Value>| {
            let read = read_object(l, root, m, false).unwrap_or_else(|| m.clone());
            crate::verbs::fits(l, root, &Value::Object(read))
        };
        let at = shapes.iter().position(fits).unwrap_or_else(|| {
            let given: Vec<usize> = shapes.iter().map(|l| gives(l, m)).collect();
            let most = given.iter().copied().max().unwrap_or(0);
            given.iter().position(|n| *n == most).unwrap_or(0)
        });
        shapes.swap(0, at);
    }
    shapes.into_iter().next()
}

/// One `k=v` an OPERATOR typed: a JSON literal where the argument's schema declares a
/// list or an object and no text (or declares nothing: any), else the text as typed,
/// which the agent's entry reads.
fn operator_text(schema: &Value, root: &Value, text: &str) -> Value {
    let leaves = leaves(schema, root);
    let holds = |kind: &str| leaves.iter().any(|l| kinds(l).contains(&kind));
    // An argument the schema leaves untyped (`any`) takes any value: an operator's JSON
    // literal (object or list) is that value; anything else is the text as typed.
    let any = schema.is_object()
        && leaves
            .iter()
            .any(|l| words(l).is_none() && kinds(l).is_empty());
    let literal = (text.starts_with('{') && text.ends_with('}'))
        || (text.starts_with('[') && text.ends_with(']'));
    if literal && (any || ((holds("object") || holds("array")) && !holds("string"))) {
        if let Ok(parsed) = serde_json::from_str::<Value>(text) {
            return parsed;
        }
    }
    Value::String(text.to_string())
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
        let mut parts = Map::new();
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
            // what a field's declaration points at (`$ref`)
            if let Some(Value::Object(d)) = decl.schema().get("definitions") {
                parts.extend(d.clone());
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
        if !parts.is_empty() {
            schema["definitions"] = Value::Object(parts);
        }
    }
    Some(schema)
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

/// The payload of a one-shot call an OPERATOR typed as `k=v` pairs ([`operator_text`]):
/// the entry of the agent called reads it. An agent or verb not declared here (a
/// one-shot kernel has no peers) leaves the text as written.
///
/// # Errors
/// The refusal naming every value that is not its declared type.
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
    let schema = verb_schema(kernel, target, verb, &text).unwrap_or(Value::Null);
    let mut out = Map::new();
    out.insert("type".to_string(), Value::String(verb.to_string()));
    for (k, v) in pairs {
        let prop = schema.get("properties").and_then(|p| p.get(k));
        let value = operator_text(prop.unwrap_or(&Value::Null), &schema, v);
        out.insert(k.clone(), value);
    }
    crate::verbs::wrong_types(verb, &schema, &out)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// `v` read by `schema`, as the entry reads it.
    fn done(schema: &Value, v: Value) -> Value {
        read(schema, schema, &v).unwrap_or(v)
    }

    #[test]
    fn a_text_reads_as_the_declared_type_and_stays_text_where_it_does_not() {
        // declared, the texts that read and what they are, the texts that stay
        let table: Vec<(Value, Vec<(&str, Value)>, Vec<&str>)> = vec![
            (
                json!({"type": "string"}),
                vec![],
                vec!["007", "true", "", " a ", "null"],
            ),
            (
                json!({"type": "integer"}),
                vec![
                    ("7", json!(7)),
                    ("-7", json!(-7)),
                    (" 7\n", json!(7)),
                    ("0", json!(0)),
                ],
                vec!["007", "+5", "1.0", "1e3", "\u{661}", "", "-", "many", "[1]"],
            ),
            (
                json!({"type": "number"}),
                vec![
                    ("7", json!(7)),
                    ("1.5", json!(1.5)),
                    ("-0.25", json!(-0.25)),
                    ("1e3", json!(1000.0)),
                ],
                vec!["NaN", "inf", "1,5", "+5", ".5", "007", ""],
            ),
            (
                json!({"type": "boolean"}),
                vec![("true", json!(true)), (" false\n", json!(false))],
                vec!["True", "yes", "1", ""],
            ),
            (
                json!({"type": "string", "enum": ["calm", "loud"]}),
                vec![(" calm\n", json!("calm"))],
                vec!["calm", "Calm", ""],
            ),
            (
                json!({"enum": [1, 2]}),
                vec![("2", json!(2))],
                vec!["3", "x"],
            ),
            (json!({"const": 4}), vec![("4", json!(4))], vec!["5"]),
            (
                json!({"type": "array", "items": {"type": "integer"}}),
                vec![
                    ("", json!([])),
                    ("\n", json!([])),
                    ("[1,2]", json!([1, 2])),
                    // each item by its own declaration
                    (" [\"3\", 4]\n", json!([3, 4])),
                ],
                vec![
                    "one",
                    "7",
                    "[1,2",
                    "[1] [2]",
                    "{}",
                    "[object Object]",
                    // a number no runtime holds, as for JSON off the wire
                    "[9223372036854775808]",
                    "[[1e400]]",
                ],
            ),
            (
                json!({"type": "object", "properties": {"n": {"type": "integer"}, "t": {"type": "string"}, "l": {"type": "array"}}}),
                vec![
                    ("", json!({})),
                    ("{}", json!({})),
                    (
                        r#"{"n": "7", "t": "7", "l": "[\"a\"]", "x": "[1]"}"#,
                        json!({"n": 7, "t": "7", "l": ["a"], "x": "[1]"}),
                    ),
                ],
                vec!["x", "[]", r#"{"n": 7"#, r#""{}""#, "[object Object]"],
            ),
            // JSON in what takes a text is that text
            (
                json!({"type": ["string", "object", "array"]}),
                vec![],
                vec!["{}", "[1]", r#"{"n": 7}"#],
            ),
            (Value::Null, vec![], vec!["42", ""]),
            (json!({"description": "anything"}), vec![], vec!["42", ""]),
        ];
        for (schema, reads, stays) in table {
            for (text, want) in reads {
                assert_eq!(done(&schema, json!(text)), want, "{schema} {text:?}");
            }
            for text in stays {
                assert_eq!(
                    read(&schema, &schema, &json!(text)),
                    None,
                    "{schema} {text:?}"
                );
            }
        }
        // any width, its digits kept
        let wide = "123456789012345678901234567890";
        assert_eq!(
            done(&json!({"type": "integer"}), json!(wide)).to_string(),
            wide
        );
    }

    #[test]
    fn several_kinds_take_the_text_first_else_the_first_that_reads() {
        let shell = json!({"anyOf": [{"type": "boolean"}, {"type": "string", "enum": ["login"]}]});
        assert_eq!(done(&shell, json!("false")), json!(false));
        assert_eq!(done(&shell, json!("login")), json!("login"));
        assert_eq!(done(&shell, json!("other")), json!("other"));
        // a number or a name: text is one of them
        let id_or_name = json!({"anyOf": [{"type": "integer"}, {"type": "string"}]});
        assert_eq!(done(&id_or_name, json!("106")), json!("106"));
        let count_or_list = json!({"type": ["integer", "array"], "items": {"type": "integer"}});
        assert_eq!(done(&count_or_list, json!("3")), json!(3));
        assert_eq!(done(&count_or_list, json!("")), json!([]));
        assert_eq!(done(&count_or_list, json!(["3"])), json!([3]));
        // of several lists, the one the items fit as they are, else read
        let lists = json!({"anyOf": [
            {"type": "array", "items": {"type": "integer"}},
            {"type": "array", "items": {"type": "string"}}
        ]});
        assert_eq!(done(&lists, json!(["1", "2"])), json!(["1", "2"]));
        let lists = json!({"anyOf": [
            {"type": "array", "items": {"type": "boolean"}},
            {"type": "array", "items": {"type": "integer"}}
        ]});
        assert_eq!(done(&lists, json!(["1", "2"])), json!([1, 2]));
    }

    #[test]
    fn the_empty_text_and_null_by_what_the_declaration_takes() {
        let null = |t: &str| json!({"type": [t, "null"]});
        assert_eq!(done(&null("string"), json!("")), json!(""));
        assert_eq!(done(&null("array"), json!("")), json!([]));
        assert_eq!(done(&null("object"), json!("")), json!({}));
        for t in ["integer", "number", "boolean"] {
            assert_eq!(done(&null(t), json!("")), Value::Null, "{t}");
            assert_eq!(done(&json!({"type": t}), json!("")), json!(""), "{t}");
        }
        let word = json!({"anyOf": [{"enum": ["a"]}, {"type": "null"}]});
        assert_eq!(done(&word, json!("")), Value::Null);
        for t in ["string", "array", "object", "integer"] {
            assert_eq!(done(&null(t), Value::Null), Value::Null, "{t}");
        }
    }

    #[test]
    fn a_value_is_read_through_every_way_a_schema_holds_another() {
        let int = json!({"type": "integer"});
        let list = json!({"type": "array", "items": int});
        // an object's fields, a map's values, a list of lists
        let schema = json!({"type": "object", "properties": {"n": int},
                            "additionalProperties": {"type": "boolean"}});
        assert_eq!(
            done(&schema, json!({"n": "1", "k": "true", "x": "no"})),
            json!({"n": 1, "k": true, "x": "no"})
        );
        let grid = json!({"type": "array", "items": list});
        assert_eq!(
            done(&grid, json!([["1"], "", ["2", "3"]])),
            json!([[1], [], [2, 3]])
        );
        // by place
        let pair = json!({"type": "array", "items": [int, {"type": "string"}]});
        assert_eq!(done(&pair, json!(["1", "2"])), json!([1, "2"]));
        // `$ref`, one that points at itself, `allOf`
        let root = json!({"type": "object",
            "properties": {"node": {"$ref": "#/definitions/node"}},
            "definitions": {"node": {"type": "object", "properties": {
                "n": int, "next": {"$ref": "#/definitions/node"}}}}});
        assert_eq!(
            done(&root, json!({"node": {"n": "1", "next": {"n": "2"}}})),
            json!({"node": {"n": 1, "next": {"n": 2}}})
        );
        let turning = json!({"$ref": "#"});
        assert_eq!(done(&turning, json!("1")), json!("1"));
        let both = json!({"allOf": [
            {"type": "object", "properties": {"a": int}},
            {"properties": {"b": {"type": "boolean"}}}
        ]});
        assert_eq!(
            done(&both, json!({"a": "1", "b": "true"})),
            json!({"a": 1, "b": true})
        );
        // an object of several shapes: read by the one whose required fields it gives
        let shapes = json!({"oneOf": [
            {"type": "object", "required": ["n"], "additionalProperties": false,
             "properties": {"n": {"type": "string"}}},
            {"type": "object", "required": ["n", "m"], "additionalProperties": false,
             "properties": {"n": int, "m": int}}
        ]});
        assert_eq!(done(&shapes, json!({"n": "1"})), json!({"n": "1"}));
        assert_eq!(
            done(&shapes, json!({"n": "1", "m": "2"})),
            json!({"n": 1, "m": 2})
        );
        // fields beside the alternatives hold for each of them
        let beside = json!({"type": "object", "properties": {"n": int}, "anyOf": [
            {"required": ["a"], "properties": {"a": int}},
            {"required": ["b"], "properties": {"b": int}}
        ]});
        assert_eq!(
            done(&beside, json!({"n": "1", "b": "2"})),
            json!({"n": 1, "b": 2})
        );
    }

    #[test]
    fn a_value_that_fits_is_not_touched() {
        let schema = json!({"type": "object", "properties": {
            "limit": {"type": ["integer", "null"]}, "path": {"type": "string"},
            "ids": {"type": "array", "items": {"type": "integer"}}}});
        let v = json!({"limit": 7, "path": "007", "ids": [1], "other": "3"});
        assert_eq!(read(&schema, &schema, &v), None);
    }

    #[tokio::test]
    async fn an_operators_pairs_go_out_as_the_declarations_of_the_root_ask() {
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
        // a number goes out as typed: the entry reads it
        let p = operator_payload(&kernel, "kernel", "ps", &pairs(&[("limit", "7")])).unwrap();
        assert_eq!(p["limit"], json!("7"), "the entry reads it");
        let p = operator_payload(&kernel, "kernel", "reflect", &pairs(&[("verb", "7")])).unwrap();
        assert_eq!(p["verb"], json!("7"));
        // a list only where the declaration names one: the fields of the record a create
        // or update concerns are declared by ITS record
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
        assert_eq!(p["delete_lock"], json!("true"));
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
        let text = |schema: &Value, t: &str| operator_text(schema, schema, t);
        let list = json!({"type": "array", "items": {"type": "integer"}});
        assert_eq!(text(&list, "[1,2]"), json!([1, 2]));
        assert_eq!(text(&list, "one"), json!("one"));
        assert_eq!(text(&json!({"type": "string"}), "[1,2]"), json!("[1,2]"));
        assert_eq!(text(&json!({"type": "integer"}), "42"), json!("42"));
        // undeclared stays text; declared-untyped (`any`) takes a JSON literal
        assert_eq!(text(&Value::Null, "{\"a\":1}"), json!("{\"a\":1}"));
        let any = json!({"description": "anything"});
        assert_eq!(text(&any, "{\"a\":1}"), json!({"a": 1}));
        assert_eq!(text(&any, "x{"), json!("x{"));
    }
}
