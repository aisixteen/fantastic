//! Values in a model family's own notation: `{key:value,…}` and `[value,…]`, a text between
//! quote marks of the family, anything else bare. A bare value but null is given as its text:
//! the notation does not say which are numbers. A quote mark or a call marker inside a text is
//! written with its first char as an entity, a char of the notation in a name as one too.

use super::xml::{mark, name_in, name_out, unmark};
use serde_json::{json, Map, Value};

/// The chars of the notation a name cannot hold as they are.
const IN_NAMES: [char; 9] = ['{', '}', '[', ']', '(', ')', ':', ',', ';'];

/// A notation: its quote mark, and what no text in it may hold unmarked (the mark included).
pub(super) struct Notation {
    pub quote: &'static str,
    pub tags: Vec<String>,
}

impl Notation {
    fn tags(&self) -> Vec<&str> {
        self.tags.iter().map(String::as_str).collect()
    }

    /// A name as the notation holds it.
    pub(super) fn name(name: &str) -> String {
        if name.is_empty() {
            return "&#;".to_string();
        }
        let ends = name.trim() != name;
        let mut out = String::new();
        // `;` closes an entity, so it is one itself only where the text has it
        for piece in
            name.split_inclusive(|c: char| IN_NAMES.contains(&c) || (ends && c.is_whitespace()))
        {
            let last = piece.chars().next_back().expect("a piece is not empty");
            let special = IN_NAMES.contains(&last) || (ends && last.is_whitespace());
            let plain = if special {
                &piece[..piece.len() - last.len_utf8()]
            } else {
                piece
            };
            out.push_str(&name_out(plain));
            if special {
                out.push_str(&format!("&#{};", u32::from(last)));
            }
        }
        out
    }

    /// `v` written.
    pub(super) fn write(&self, v: &Value) -> String {
        let mut out = String::new();
        self.push(&self.tags(), &mut out, v);
        out
    }

    fn push(&self, tags: &[&str], out: &mut String, v: &Value) {
        match v {
            Value::String(s) => {
                out.push_str(self.quote);
                out.push_str(&mark(tags, s));
                out.push_str(self.quote);
            }
            Value::Array(a) => {
                out.push('[');
                for (i, v) in a.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    self.push(tags, out, v);
                }
                out.push(']');
            }
            Value::Object(m) => {
                // the family's templates sort the names
                let mut keys: Vec<&String> = m.keys().collect();
                keys.sort_by_key(|k| (k.to_lowercase(), (*k).clone()));
                out.push('{');
                for (i, k) in keys.into_iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    out.push_str(&Self::name(k));
                    out.push(':');
                    self.push(tags, out, &m[k]);
                }
                out.push('}');
            }
            other => out.push_str(&other.to_string()),
        }
    }

    /// `v` as the family's parser gave it, its names and texts read back.
    pub(super) fn read(&self, v: Value) -> Value {
        fn walk(tags: &[&str], v: Value) -> Value {
            match v {
                Value::String(s) => Value::String(unmark(tags, &s)),
                Value::Array(a) => Value::Array(a.into_iter().map(|v| walk(tags, v)).collect()),
                Value::Object(m) => Value::Object(
                    m.into_iter()
                        .map(|(k, v)| {
                            let k = if k == "&#;" {
                                String::new()
                            } else {
                                name_in(&k)
                            };
                            (k, walk(tags, v))
                        })
                        .collect(),
                ),
                other => other,
            }
        }
        walk(&self.tags(), v)
    }
}

/// The schema that lets the family's parser read `v` with one type marked, null; every other
/// bare value stays its text.
pub(super) fn nulls_only(v: &Value) -> Value {
    fn put(into: &mut Map<String, Value>, v: &Value) {
        into.insert("type".into(), json!(["null"]));
        match v {
            Value::Object(m) => {
                let props = into
                    .entry("properties")
                    .or_insert_with(|| Value::Object(Map::new()));
                for (k, v) in m {
                    let p = props
                        .as_object_mut()
                        .expect("an object")
                        .entry(k.clone())
                        .or_insert_with(|| Value::Object(Map::new()));
                    put(p.as_object_mut().expect("an object"), v);
                }
            }
            Value::Array(a) => {
                let items = into
                    .entry("items")
                    .or_insert_with(|| Value::Object(Map::new()));
                for v in a {
                    put(items.as_object_mut().expect("an object"), v);
                }
            }
            _ => {}
        }
    }
    let mut out = Map::new();
    put(&mut out, v);
    Value::Object(out)
}
