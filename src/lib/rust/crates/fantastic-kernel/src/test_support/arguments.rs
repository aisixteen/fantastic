//! EVERY ARGUMENT an agent declares, tried through the entry its calls and records go
//! through, in two requests a verb or record: one that gives every argument as text, one
//! that gives each a wrong text. Both are made from the declaration itself, so an agent or
//! an argument that is new is tried without a new test.

use crate::bundle::Bundle;
use crate::declared::record::RECORD;
use crate::typing::{from_text, item_of, kinds, leaves, list_of, shape_of, takes_text, words};
use crate::verbs::{fits, required_alternatives, validate, wanted, RecordDecl, Verb};
use serde_json::{json, Map, Value};

/// A text no argument that is not text reads as.
const WRONG: &str = "no such value";

/// Texts a declared `pattern` or length is tried with; the first ones look like values of
/// other types, and must stay the texts they are.
const TEXTS: [&str; 14] = [
    "007",
    "true",
    "null",
    "7",
    "a",
    "ab",
    "text",
    "/a",
    "a.b",
    "a/b.md",
    "2026-01-02",
    "a@b.test",
    "http://a.test/b",
    "wss://a.test/b",
];

/// `check` of every bundle of `all`, each on a thread of its own: what they find.
pub fn of_each(
    all: &crate::bundle::BundleRegistry,
    check: fn(&dyn Bundle) -> Vec<String>,
) -> Vec<String> {
    std::thread::scope(|scope| {
        let runs: Vec<_> = all
            .catalog()
            .map(|(_, bundle)| scope.spawn(move || check(bundle.as_ref())))
            .collect();
        runs.into_iter()
            .flat_map(|run| run.join().expect("the check ends"))
            .collect()
    })
}

/// What is wrong when every declared argument of `bundle` (its verbs and its record) is
/// given as TEXT: nothing, when the entry reads each as the value the declaration states.
#[must_use]
pub fn unread(bundle: &dyn Bundle) -> Vec<String> {
    let mut out = unread_verbs(bundle.name(), bundle.verbs());
    let sample = record_sample(bundle.record());
    let typed = bundle.check_record("update_agent", &sample);
    let text = bundle.check_record("update_agent", &texts_of(&sample));
    compare(&mut out, &format!("{} record", bundle.name()), typed, text);
    out
}

/// The calls [`unread`] is asked with, typed: each verb of `bundle` with every argument.
#[must_use]
pub fn requests(bundle: &dyn Bundle) -> Vec<(&'static Verb, Value)> {
    bundle
        .verbs()
        .iter()
        .flat_map(|v| samples_of(v.schema()).into_iter().map(move |s| (v, s)))
        .collect()
}

/// [`unread`] of a list of verbs.
#[must_use]
pub fn unread_verbs(agent: &str, verbs: &[Verb]) -> Vec<String> {
    let mut out = Vec::new();
    for verb in verbs {
        for sample in samples_of(verb.schema()) {
            let typed = validate(verb.name, verb.schema(), &sample);
            let text = validate(verb.name, verb.schema(), &text_of(&sample));
            compare(&mut out, &format!("{agent}.{}", verb.name), typed, text);
        }
    }
    out
}

fn compare<T: PartialEq + std::fmt::Debug>(
    out: &mut Vec<String>,
    what: &str,
    typed: Result<T, Value>,
    text: Result<T, Value>,
) {
    match (typed, text) {
        (Ok(typed), Ok(text)) if typed == text => {}
        (Ok(typed), text) => out.push(format!("{what}:\n  typed {typed:?}\n  text  {text:?}")),
        (Err(r), _) => out.push(format!("{what}: the sample itself is refused: {r}")),
    }
}

/// What is wrong when every declared argument of `bundle` that takes no free text is given
/// a wrong one, all in one request: nothing, when the refusal names each by its full path
/// with what is wanted, says the verb and lists the arguments.
#[must_use]
pub fn unrefused(bundle: &dyn Bundle) -> Vec<String> {
    let mut out = unrefused_verbs(bundle.name(), bundle.verbs());
    let own = bundle.record();
    let sample = record_sample(own);
    let (mut given, mut wrongs) = (Map::new(), Vec::new());
    for (k, v) in &sample {
        let schema = [own.schema(), RECORD.schema()]
            .into_iter()
            .find(|s| s["properties"].get(k).is_some());
        let mut one = Map::new();
        one.insert(k.clone(), v.clone());
        if let Some(schema) = schema {
            one = wrong_object(schema, schema, &one, "", &mut wrongs);
        }
        given.extend(one);
    }
    let takes: Vec<String> = crate::verbs::args(own.schema())
        .into_iter()
        .map(|a| a.name)
        .filter(|k| !fixed(k))
        .collect();
    let refused = bundle.check_record("update_agent", &given).err();
    judge(
        &mut out,
        bundle.name(),
        "update_agent",
        &takes,
        &wrongs,
        refused,
    );
    out
}

/// [`unrefused`] of a list of verbs.
#[must_use]
pub fn unrefused_verbs(agent: &str, verbs: &[Verb]) -> Vec<String> {
    let mut out = Vec::new();
    for verb in verbs {
        let schema = verb.schema();
        let takes: Vec<String> = crate::verbs::args(schema)
            .into_iter()
            .map(|a| a.name)
            .collect();
        for sample in samples_of(schema) {
            let Value::Object(sample) = sample else {
                continue;
            };
            let mut wrongs = Vec::new();
            let given = wrong_object(schema, schema, &sample, "", &mut wrongs);
            let refused = validate(verb.name, schema, &Value::Object(given)).err();
            judge(&mut out, agent, verb.name, &takes, &wrongs, refused);
        }
    }
    out
}

/// A place given a wrong text: its path and what is wanted there.
type Wrong = (String, String);

fn judge(
    out: &mut Vec<String>,
    agent: &str,
    verb: &str,
    takes: &[String],
    wrongs: &[Wrong],
    refused: Option<Value>,
) {
    let Some(r) = refused else {
        if !wrongs.is_empty() {
            out.push(format!("{agent}.{verb}: {WRONG:?} is taken at {wrongs:?}"));
        }
        return;
    };
    let error = r["error"].as_str().unwrap_or("");
    let hint = r["hint"].as_str().unwrap_or("");
    for (at, want) in wrongs {
        if !error.contains(&format!("'{at}' must be {want}, got ")) {
            out.push(format!(
                "{agent}.{verb}: `{at}` ({want}) is not named: {error}"
            ));
        }
    }
    let first = wrongs.iter().any(|(at, _)| r["arg"] == json!(at));
    if !first || r["verb"] != json!(verb) || !takes.iter().all(|a| hint.contains(a.as_str())) {
        out.push(format!("{agent}.{verb}: {wrongs:?} is refused as {r}"));
    }
}

// ─── the request ────────────────────────────────────────────────────────────

/// The call that gives every declared argument; of arguments that shut each other out, one
/// call for each.
fn samples_of(schema: &Value) -> Vec<Value> {
    let Some(Value::Object(all)) = object(schema, schema, &[]) else {
        return vec![json!({})];
    };
    let Some(("oneOf", groups)) = required_alternatives(schema) else {
        return vec![Value::Object(all)];
    };
    let named: Vec<&str> = groups.iter().flatten().copied().collect();
    groups
        .iter()
        .map(|group| {
            let mut one = all.clone();
            one.retain(|k, _| !named.contains(&k.as_str()) || group.contains(&k.as_str()));
            Value::Object(one)
        })
        .collect()
}

/// Whether no write may carry the record field `k`.
fn fixed(k: &str) -> bool {
    ["handler_module", "parent_id"].contains(&k) || crate::agent::RESERVED_RECORD_KEYS.contains(&k)
}

/// The record with every field of its own and every field all records have, the ones no
/// write may carry left out.
fn record_sample(own: &RecordDecl) -> Map<String, Value> {
    let mut out = Map::new();
    for schema in [RECORD.schema(), own.schema()] {
        if let Some(Value::Object(m)) = object(schema, schema, &[]) {
            out.extend(m.into_iter().filter(|(k, _)| !fixed(k)));
        }
    }
    out
}

/// The object `schema` declares with every field in it; none when a required one has no
/// value a text can say.
fn object(schema: &Value, root: &Value, path: &[&str]) -> Option<Value> {
    let mut out = Map::new();
    for (k, p) in schema["properties"].as_object().into_iter().flatten() {
        if let Some(v) = value(p, root, path) {
            out.insert(k.clone(), v);
        }
    }
    let rest = &schema["additionalProperties"];
    if rest.is_object() {
        out.extend(value(rest, root, path).map(|v| ("key".to_string(), v)));
    }
    schema["required"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .all(|k| out.contains_key(k))
        .then_some(Value::Object(out))
}

/// The declarations `schema` names, its alternatives' included.
fn named_in(schema: &Value) -> Vec<&str> {
    let alternatives = ["anyOf", "oneOf", "allOf"]
        .into_iter()
        .filter_map(|k| schema.get(k).and_then(Value::as_array))
        .flatten();
    std::iter::once(schema)
        .chain(alternatives)
        .filter_map(|s| s.get("$ref").and_then(Value::as_str))
        .collect()
}

/// A value `schema` takes and a text can say, of a kind that is not text where it has one.
/// `path` is the declarations it stands inside: one that holds itself (a tree, a JSON
/// schema) is entered once.
fn value(schema: &Value, root: &Value, path: &[&str]) -> Option<Value> {
    let names = named_in(schema);
    if names.iter().any(|n| path.contains(n)) {
        return None;
    }
    let path = &[path, &names].concat();
    let leaves = leaves(schema, root);
    let mut text = None;
    for leaf in &leaves {
        let leaf: &Value = leaf;
        if let Some(words) = words(leaf) {
            text = text.or_else(|| words.iter().find(|w| !w.is_null()).cloned());
            continue;
        }
        let kinds = kinds(leaf);
        if kinds.is_empty() {
            text = text.or(Some(json!("007")));
        }
        for kind in kinds {
            match of_kind(kind, leaf, root, path) {
                // where the text itself is what the argument takes, no text says this one
                Some(v)
                    if text_of(&v)
                        .as_str()
                        .is_some_and(|t| leaves.iter().any(|l| takes_text(l, t))) =>
                {
                    text = text.or(v.is_string().then_some(v));
                }
                Some(v) => return Some(v),
                None => {}
            }
        }
    }
    text
}

/// A value of `kind`, one of the kinds of `leaf`, within its bounds.
fn of_kind(kind: &str, leaf: &Value, root: &Value, path: &[&str]) -> Option<Value> {
    let fit = |v: &Value| fits(leaf, root, v);
    let bounds = ["minimum", "maximum", "exclusiveMinimum"]
        .into_iter()
        .filter_map(|k| leaf.get(k).and_then(Value::as_f64));
    match kind {
        "string" => {
            let long = "a".repeat(64);
            let text = TEXTS
                .into_iter()
                .chain([long.as_str()])
                .map(|t| json!(t))
                .find(fit);
            assert!(text.is_some(), "no sample text fits {leaf}");
            text
        }
        #[allow(clippy::cast_possible_truncation)]
        "integer" => [7, 0]
            .into_iter()
            .chain(bounds.flat_map(|b| [b as i64, b as i64 + 1]))
            .map(|n| json!(n))
            .find(fit),
        "number" => [2.5]
            .into_iter()
            .chain(bounds.flat_map(|b| [b + 0.5, b, b - 0.5]))
            .map(|n| json!(n))
            .find(fit),
        "boolean" => Some(json!(true)),
        "array" => {
            let least = leaf.get("minItems").and_then(Value::as_u64).unwrap_or(0);
            let list = match leaf.get("items") {
                Some(Value::Array(places)) => {
                    places.iter().filter_map(|p| value(p, root, path)).collect()
                }
                Some(item) => value(item, root, path)
                    .map(|v| vec![v; usize::try_from(least).unwrap_or(1).max(1)])
                    .unwrap_or_default(),
                None => Vec::new(),
            };
            Some(Value::Array(list)).filter(fit)
        }
        "object" => object(leaf, root, path).filter(fit),
        "null" => None,
        other => panic!("an unknown kind {other} in {leaf}"),
    }
}

/// `v` as a form that marks no types writes it: every value the text of it, the empty
/// list and object the empty text.
fn text_of(v: &Value) -> Value {
    match v {
        Value::Object(m) if !m.is_empty() => Value::Object(texts_of(m)),
        Value::Array(a) if !a.is_empty() => Value::Array(a.iter().map(text_of).collect()),
        Value::String(_) => v.clone(),
        Value::Object(_) | Value::Array(_) | Value::Null => json!(""),
        other => Value::String(other.to_string()),
    }
}

fn texts_of(m: &Map<String, Value>) -> Map<String, Value> {
    m.iter().map(|(k, v)| (k.clone(), text_of(v))).collect()
}

// ─── the wrong request ──────────────────────────────────────────────────────

/// `m`, which `schema` declares, with a wrong text wherever none is taken; each such place
/// goes to `out`.
fn wrong_object(
    schema: &Value,
    root: &Value,
    m: &Map<String, Value>,
    at: &str,
    out: &mut Vec<Wrong>,
) -> Map<String, Value> {
    m.iter()
        .map(|(k, v)| {
            let decl = schema["properties"]
                .get(k)
                .or(Some(&schema["additionalProperties"]).filter(|r| r.is_object()));
            let at = if at.is_empty() {
                k.clone()
            } else {
                format!("{at}.{k}")
            };
            let v = decl.map_or_else(|| v.clone(), |d| wrong(d, root, v, &at, out));
            (k.clone(), v)
        })
        .collect()
}

fn wrong(schema: &Value, root: &Value, v: &Value, at: &str, out: &mut Vec<Wrong>) -> Value {
    let leaves = leaves(schema, root);
    let before = out.len();
    let inside = match v {
        Value::Object(m) => shape_of(schema, root, m).map(|shape| {
            let several = leaves
                .iter()
                .filter(|l| l["properties"].is_object())
                .count()
                > 1;
            let mut given = wrong_object(&shape, root, m, at, out);
            // the words that say which of several shapes it is stay right
            if several {
                for (k, x) in m {
                    if shape["properties"].get(k).and_then(words).is_some() {
                        given.insert(k.clone(), x.clone());
                        out.retain(|(p, _)| *p != format!("{at}.{k}"));
                    }
                }
            }
            Value::Object(given)
        }),
        Value::Array(items) => list_of(schema, root, items).map(|list| {
            let items = items.iter().enumerate().map(|(i, x)| {
                item_of(&list, i).map_or_else(
                    || x.clone(),
                    |item| wrong(item, root, x, &format!("{at}[{i}]"), out),
                )
            });
            Value::Array(items.collect())
        }),
        _ => None,
    };
    if let Some(inside) = inside.filter(|_| out.len() > before) {
        return inside;
    }
    let taken =
        |l: &std::borrow::Cow<'_, Value>| takes_text(l, WRONG) || from_text(l, WRONG).is_some();
    if leaves.iter().any(taken) {
        return v.clone();
    }
    out.push((at.to_string(), wanted(schema, root)));
    json!(WRONG)
}
