//! One `can` line: a target and a level held on it (grant model v9, #754).
//!
//! A record's `can` is `{target: {call: [verbs]} | {update: [fields]} |
//! {create: {who: [ids], what: "*" | {bundle: {field: value}}}} |
//! {call: [verbs], create: {…}}}`. A target is a literal local agent id or
//! `$parent`. It holds one level, or `call` and `create` together (two lines on
//! one target, each checked as alone); `update` is always alone. `*` means
//! everything in any slot (verbs, fields, ids, bundles); a target is never a
//! wildcard. Peer targets (`<guid>|<agent>`, `<guid>|*`) are parked.

use crate::refusal::text;
use serde_json::{Map, Value};
use std::collections::BTreeMap;

/// The agent a line is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// A literal local agent id.
    Id(String),
    /// The holder's parent (`$parent`); `call` level only.
    Parent,
}

/// The bundles a `create` line selects.
#[derive(Debug, Clone, PartialEq)]
pub enum What {
    /// `what: "*"` — every bundle, every field.
    All,
    /// `{bundle | "*": {field | "*": value | "*"}}`. A bundle key is the bundle's
    /// registered name as `handler_module` shows it (a meta bundle by its own name);
    /// `"*"` as a bundle key covers every bundle, as a field key every field.
    Bundles(BTreeMap<String, Map<String, Value>>),
}

/// The level a line holds on its target. `update` includes `call`, and
/// `create` includes `update`.
#[derive(Debug, Clone, PartialEq)]
pub enum Level {
    /// The verbs it may call on the target's tree.
    Call(Vec<String>),
    /// The fields it may change on the target's tree.
    Update(Vec<String>),
    /// Creating directly under the target: `who` ids (at most one trailing `*`
    /// each) and the bundles `what` allows.
    Create {
        /// The ids it may create, each with at most one trailing `*`.
        who: Vec<String>,
        /// The bundles, and the fields of each, it may create.
        what: What,
    },
}

/// One `can` line.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    /// The agent the line is about.
    pub target: Target,
    /// The level held on it.
    pub level: Level,
}

/// Does `id` match the id pattern of `CreateAgent.id`?
fn is_agent_id(id: &str) -> bool {
    crate::verbs::check_agent_id("can", "id", id).is_ok()
}

/// A verb, field or bundle name: no `\` and no control character (a `who` goes into
/// a Cedar `like` pattern, and the glue samples ids with `\u{1}`).
fn bad_name(name: &str) -> bool {
    name.chars().any(|c| c == '\\' || c.is_control())
}

fn repr(s: &str) -> String {
    fantastic_bundle::quote_str(s)
}

/// A slot that must be a list of names.
fn names(target: &str, slot: &str, v: &Value) -> Result<Vec<String>, String> {
    let Some(items) = v.as_array() else {
        return Err(text(
            "can.not_names",
            &[("target", &repr(target)), ("slot", slot)],
        ));
    };
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let Some(s) = item.as_str() else {
            return Err(text(
                "can.not_names",
                &[("target", &repr(target)), ("slot", slot)],
            ));
        };
        out.push(s.to_string());
    }
    Ok(out)
}

/// The `who` slot of a `create`: ids, each with at most one trailing `*`; `"*"` is
/// every id.
fn who(target: &str, v: &Value) -> Result<Vec<String>, String> {
    let ids = names(target, "create.who", v)?;
    for id in &ids {
        let stars = id.matches('*').count();
        let stem = id.strip_suffix('*').unwrap_or(id);
        let ok = match stars {
            0 => is_agent_id(id),
            1 if id.ends_with('*') => stem.is_empty() || is_agent_id(stem),
            _ => false,
        };
        if !ok {
            return Err(text(
                "can.who_id",
                &[("target", &repr(target)), ("id", &repr(id))],
            ));
        }
    }
    Ok(ids)
}

/// The `what` slot of a `create`: `"*"` or `{bundle | "*": {field | "*": value | "*"}}`.
fn what(target: &str, v: &Value) -> Result<What, String> {
    if v.as_str() == Some("*") {
        return Ok(What::All);
    }
    let Some(bundles) = v.as_object() else {
        return Err(text("can.what_shape", &[("target", &repr(target))]));
    };
    let mut out = BTreeMap::new();
    for (bundle, fields) in bundles {
        if bundle.is_empty() || bad_name(bundle) {
            return Err(text(
                "can.what_bundle",
                &[("target", &repr(target)), ("bundle", &repr(bundle))],
            ));
        }
        let Some(fields) = fields.as_object() else {
            return Err(text(
                "can.what_fields",
                &[("target", &repr(target)), ("bundle", &repr(bundle))],
            ));
        };
        for field in fields.keys() {
            if field.is_empty() || bad_name(field) {
                return Err(text(
                    "can.what_field",
                    &[
                        ("target", &repr(target)),
                        ("bundle", &repr(bundle)),
                        ("field", &repr(field)),
                    ],
                ));
            }
        }
        out.insert(bundle.clone(), fields.clone());
    }
    Ok(What::Bundles(out))
}

/// The levels of a target's entry: one of call, update, create, or call and
/// create together.
fn levels(target: &str, v: &Value) -> Result<Vec<Level>, String> {
    let Some(entry) = v.as_object() else {
        return Err(text("can.entry_shape", &[("target", &repr(target))]));
    };
    let pair = entry.len() == 2 && entry.contains_key("call") && entry.contains_key("create");
    if entry.len() != 1 && !pair {
        return Err(text(
            "can.levels",
            &[("target", &repr(target)), ("n", &entry.len().to_string())],
        ));
    }
    entry
        .iter()
        .map(|(key, slot)| level(target, key, slot))
        .collect()
}

/// One level key of a target's entry and its slot.
fn level(target: &str, key: &str, slot: &Value) -> Result<Level, String> {
    let lvl = match key {
        "call" => Level::Call(names(target, "call", slot)?),
        "update" => Level::Update(names(target, "update", slot)?),
        "create" => {
            let Some(c) = slot.as_object() else {
                return Err(text("can.create_shape", &[("target", &repr(target))]));
            };
            if let Some(k) = c.keys().find(|k| *k != "who" && *k != "what") {
                return Err(text(
                    "can.create_key",
                    &[("target", &repr(target)), ("key", &repr(k))],
                ));
            }
            let (Some(w), Some(t)) = (c.get("who"), c.get("what")) else {
                return Err(text("can.create_needs", &[("target", &repr(target))]));
            };
            Level::Create {
                who: who(target, w)?,
                what: what(target, t)?,
            }
        }
        other => {
            return Err(text(
                "can.level_key",
                &[("target", &repr(target)), ("key", &repr(other))],
            ));
        }
    };
    if let Level::Call(ref list) | Level::Update(ref list) = lvl {
        if let Some(bad) = list.iter().find(|n| bad_name(n)) {
            return Err(text(
                "can.bad_name",
                &[
                    ("target", &repr(target)),
                    ("level", key),
                    ("name", &repr(bad)),
                ],
            ));
        }
    }
    Ok(lvl)
}

/// The target key of one line.
fn target(key: &str) -> Result<Target, String> {
    if key == "$parent" {
        return Ok(Target::Parent);
    }
    if key.contains('|') {
        return Err(text("can.peer_target", &[("target", &repr(key))]));
    }
    if key.is_empty() || key == "*" || key.starts_with('$') || !is_agent_id(key) {
        return Err(text("can.not_target", &[("target", &repr(key))]));
    }
    Ok(Target::Id(key.to_string()))
}

/// Parse a record's `can` into its lines, refusing any line outside the legal
/// shape.
///
/// # Errors
/// One line naming the first part of `v` that is not legal.
pub fn parse_can(v: &Value) -> Result<Vec<Line>, String> {
    let Some(map) = v.as_object() else {
        return Err(text("can.not_map", &[]));
    };
    let mut lines = Vec::with_capacity(map.len());
    for (key, entry) in map {
        let target = target(key)?;
        for level in levels(key, entry)? {
            if target == Target::Parent && !matches!(level, Level::Call(_)) {
                return Err(text("can.parent_call_only", &[("target", &repr(key))]));
            }
            lines.push(Line {
                target: target.clone(),
                level,
            });
        }
    }
    Ok(lines)
}
