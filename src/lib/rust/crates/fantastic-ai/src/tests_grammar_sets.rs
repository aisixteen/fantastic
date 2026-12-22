//! The two call grammars the parser and checker suites run under (#760): the shipped set
//! ([`Grammar::shipped`]) and set B (`res/test/grammar_b.json`), which writes every tag,
//! delimiter and name otherwise. Set B keeps `send` and the XML twin's `">` as the
//! shipped set writes them; every other entry differs.
//!
//! A suite written in the shipped set's spellings reaches set B through [`in_set`] (for
//! text) and [`respell`] (for a [`Call`]).

use std::sync::OnceLock;

use regex::Regex;
use serde_json::Value;

use super::Grammar;
use crate::dialect::{Call, Dialect};

/// Set B's resource file.
pub(crate) const SET_B: &str = include_str!("res/test/grammar_b.json");

/// Set B, loaded once.
pub(crate) fn set_b() -> &'static Grammar {
    static G: OnceLock<Grammar> = OnceLock::new();
    G.get_or_init(|| Grammar::load(SET_B).unwrap_or_else(|e| panic!("set B: {e}")))
}

/// The sets every two-set suite runs under: the shipped one first.
pub(crate) fn sets() -> [&'static Grammar; 2] {
    [Grammar::shipped(), set_b()]
}

/// Whether `g` is the shipped set.
pub(crate) fn is_shipped(g: &Grammar) -> bool {
    std::ptr::eq(g, Grammar::shipped())
}

/// Our JSON form's dialect, writing with `g`.
pub(crate) fn json_of(g: &'static Grammar) -> &'static Dialect {
    if is_shipped(g) {
        return crate::dialect::by_id(crate::dialect::DEFAULT_ID);
    }
    static D: OnceLock<Dialect> = OnceLock::new();
    D.get_or_init(|| crate::dialect::json::json_dialect(set_b()))
}

/// Our XML twin's dialect, writing with `g`.
pub(crate) fn xml_of(g: &'static Grammar) -> &'static Dialect {
    if is_shipped(g) {
        static A: OnceLock<Dialect> = OnceLock::new();
        return A.get_or_init(|| crate::dialect::xml::xml_dialect(Grammar::shipped()));
    }
    static B: OnceLock<Dialect> = OnceLock::new();
    B.get_or_init(|| crate::dialect::xml::xml_dialect(set_b()))
}

/// The call `c`, written in `from`, with every name written as `to` writes it: its tool
/// name, its arguments' keys, and a `send`'s routing names. A payload is the target's and
/// stays as written; so does a name `from` does not spell.
pub(crate) fn respell(from: &Grammar, c: &Call, to: &Grammar) -> Call {
    let name = from
        .tool_id(&c.name)
        .map_or_else(|| c.name.clone(), |id| to.tool(id).to_string());
    let key = |k: &String| {
        super::KEYS
            .iter()
            .find(|id| from.key(id) == k)
            .map_or_else(|| k.clone(), |id| to.key(id).to_string())
    };
    let arguments = match &c.arguments {
        Value::Object(m) => Value::Object(
            m.iter()
                .map(|(k, v)| {
                    let v = match v {
                        Value::Object(r) if *k == from.key("routing") => Value::Object(
                            r.iter()
                                .map(|(rk, rv)| {
                                    (
                                        from.route_id(rk).map_or_else(
                                            || rk.clone(),
                                            |id| to.route(id).to_string(),
                                        ),
                                        rv.clone(),
                                    )
                                })
                                .collect(),
                        ),
                        other => other.clone(),
                    };
                    (key(k), v)
                })
                .collect(),
        ),
        other => other.clone(),
    };
    Call { name, arguments }
}

/// A call written in the shipped set, as `g` writes it.
pub(crate) fn call_in(g: &Grammar, c: &Call) -> Call {
    respell(Grammar::shipped(), c, g)
}

/// `text`, written in the shipped set's spellings, as `g` writes it: every markup entry
/// (with the name an XML opener holds), and every name standing in quotes, plain or
/// escaped (`"send"`, `\"send\"`). One pass, so no replacement is replaced again.
pub(crate) fn in_set(g: &Grammar, text: &str) -> String {
    let a = Grammar::shipped();
    let names: Vec<(&str, &str)> = a
        .names()
        .into_iter()
        .map(|(_, t)| t)
        .zip(g.names().into_iter().map(|(_, t)| t))
        .collect();
    let markup: Vec<(&str, &str)> = a
        .markup()
        .into_iter()
        .map(|(_, t)| t)
        .zip(g.markup().into_iter().map(|(_, t)| t))
        .collect();
    let name_of = |n: &str| {
        names
            .iter()
            .find(|(x, _)| *x == n)
            .map_or(n, |(_, y)| *y)
            .to_string()
    };
    let markup_of = |m: &str| {
        markup
            .iter()
            .find(|(x, _)| *x == m)
            .map(|(_, y)| (*y).to_string())
    };
    // the escaped form of a markup entry: its quotes as `\"`
    let esc = |m: &str| m.replace('"', "\\\"");
    let mut alts: Vec<String> = Vec::new();
    // an XML opener with the name it holds: a call's, an argument's
    for (open, close) in [
        (a.call_open(), a.name_close()),
        (a.argument_open(), a.name_close()),
    ] {
        alts.push(format!(
            "(?:{}([A-Za-z_][A-Za-z0-9_]*){})",
            regex::escape(open),
            regex::escape(close)
        ));
        alts.push(format!(
            "(?:{}([A-Za-z_][A-Za-z0-9_]*){})",
            regex::escape(&esc(open)),
            regex::escape(&esc(close))
        ));
    }
    let mut lits: Vec<&str> = markup
        .iter()
        .map(|(x, _)| *x)
        .filter(|x| *x != a.name_close())
        .collect();
    lits.sort_by_key(|x| std::cmp::Reverse(x.len()));
    for l in &lits {
        alts.push(regex::escape(l));
        if l.contains('"') {
            alts.push(regex::escape(&esc(l)));
        }
    }
    alts.push(r#"(?:"([A-Za-z_][A-Za-z0-9_]*)")"#.to_string());
    alts.push(r#"(?:\\"([A-Za-z_][A-Za-z0-9_]*)\\")"#.to_string());
    let re = Regex::new(&alts.join("|")).expect("the translation");
    re.replace_all(text, |c: &regex::Captures| {
        let whole = &c[0];
        // an opener with its name: groups 1-2 are a call's (plain, escaped), 3-4 an argument's
        for (i, open) in [g.call_open(), g.argument_open()].into_iter().enumerate() {
            if let Some(n) = c.get(1 + 2 * i) {
                return format!("{open}{}{}", name_of(n.as_str()), g.name_close());
            }
            if let Some(n) = c.get(2 + 2 * i) {
                return format!(
                    "{}{}{}",
                    esc(open),
                    name_of(n.as_str()),
                    esc(g.name_close())
                );
            }
        }
        if let Some(n) = c.get(5) {
            return format!("\"{}\"", name_of(n.as_str()));
        }
        if let Some(n) = c.get(6) {
            return format!("\\\"{}\\\"", name_of(n.as_str()));
        }
        if let Some(m) = markup_of(whole) {
            return m;
        }
        markup
            .iter()
            .find(|(x, _)| esc(x) == whole)
            .map_or_else(|| whole.to_string(), |(_, y)| esc(y))
    })
    .into_owned()
}
