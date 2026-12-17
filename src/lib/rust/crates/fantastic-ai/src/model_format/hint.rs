//! THE CALL-FAULT HINTER (#1159): one set of call faults ([`Fault`]), each with one text file
//! (`res/texts/hint_*.txt`) that opens with the same head, and every piece of call syntax in
//! a hint a FILLER the chat's dialect writes: the form's name, the shape to write, `done`,
//! the model's own call rewritten whole. The texts hold no literal JSON or XML, so a hint is
//! rendered once and a JSON chat and an XML chat are told the same things.

use super::fill;
use crate::dialect::{Call, Dialect, DEFAULT_ID};
use crate::tool_parse::defang;
use serde_json::{Map, Value};

/// A call that cannot run, by what is wrong with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Fault {
    /// The body of the call is not readable: its syntax or its parameters.
    BrokenBody,
    /// The call is cut off before its end.
    Unclosed,
    /// The call names a tool and holds no arguments, or holds arguments and no tool.
    NoArguments,
    /// The call is written in another call form.
    OtherForm,
}

impl Fault {
    /// Every fault, in declaration order.
    #[cfg(test)]
    pub(crate) const ALL: [Fault; 4] = [Fault::BrokenBody, Fault::Unclosed, Fault::NoArguments, Fault::OtherForm];

    /// The fault's id.
    #[cfg(test)]
    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::BrokenBody => "broken_body",
            Self::Unclosed => "unclosed",
            Self::NoArguments => "no_arguments",
            Self::OtherForm => "other_form",
        }
    }

    /// The fault's text.
    pub(crate) fn text(self) -> &'static str {
        match self {
            Self::BrokenBody => include_str!("res/texts/hint_broken_body.txt"),
            Self::Unclosed => include_str!("res/texts/hint_unclosed.txt"),
            Self::NoArguments => include_str!("res/texts/hint_no_arguments.txt"),
            Self::OtherForm => include_str!("res/texts/hint_other_form.txt"),
        }
    }

    /// The fault a parser's reason is: its own texts name the unclosed call and the call
    /// with no arguments.
    pub(crate) fn of_reason(reason: &str) -> Self {
        use super::texts::{FAULT_CUT, FAULT_NO_ARGUMENTS, FAULT_NO_TOOL};
        if reason == FAULT_CUT {
            Self::Unclosed
        } else if reason == FAULT_NO_ARGUMENTS || reason == FAULT_NO_TOOL {
            Self::NoArguments
        } else {
            Self::BrokenBody
        }
    }
}

/// The `form` filler: what one call is written as, in `d`'s own words.
pub(crate) fn form_name(d: &Dialect) -> &'static str {
    if d.id == DEFAULT_ID {
        include_str!("res/texts/hint_form_json.txt")
    } else {
        include_str!("res/texts/hint_form_block.txt")
    }
}

/// The call a report shows when the model's own cannot be read: a send, its target and its
/// verb the placeholders of `res/texts/hint_skeleton.json`.
pub(crate) fn skeleton_call(d: &Dialect) -> Call {
    let g = d.grammar;
    let holes: Value = serde_json::from_str(include_str!("res/texts/hint_skeleton.json")).expect("the skeleton resource is JSON");
    let hole = |k: &str| holes.get(k).cloned().unwrap_or(Value::Null);
    let mut routing = Map::new();
    routing.insert(g.route("target_id").into(), hole("target"));
    let mut payload = Map::new();
    payload.insert("type".into(), hole("verb"));
    let mut args = Map::new();
    args.insert(g.key("routing").into(), Value::Object(routing));
    args.insert(g.key("payload").into(), Value::Object(payload));
    Call { name: g.tool("send").into(), arguments: Value::Object(args) }
}

/// One call, written in `d`'s form; empty when its template refuses it (the refusal is the
/// pass's fault, recorded by the dialect layer).
fn written(d: &Dialect, call: &Call) -> String {
    match (d.render)(std::slice::from_ref(call)) {
        Ok(w) => w,
        Err(e) => {
            super::map::record_fault(format!("{}: {e}", d.id));
            String::new()
        }
    }
}

/// A parser's reason with its `form` and `done` fillers written in `d`'s words.
pub(crate) fn fill_reason(d: &Dialect, reason: &str) -> String {
    let g = d.grammar;
    let done = written(d, &Call { name: g.tool("done").into(), arguments: Value::Object(Map::new()) });
    fill(reason, &[("form", form_name(d)), ("done", &done)])
}

/// The report of a call fault, written once in `d`'s form.
///
/// `reason` is what the reader said (its own text, with `{form}` and `{done}` still to
/// fill), `at` the 1-based line and column where the call starts, `block` the model's own
/// text of the call, shown whole and defanged, and `rewritten` its call written as `d`
/// writes it, when it can be read.
pub(crate) fn report(d: &Dialect, fault: Fault, reason: &str, at: Option<(usize, usize)>, block: &str, rewritten: Option<&str>) -> String {
    let g = d.grammar;
    let form = form_name(d);
    let skeleton = written(d, &skeleton_call(d));
    let done = written(d, &Call { name: g.tool("done").into(), arguments: Value::Object(Map::new()) });
    let head = match at {
        Some((line, col)) => fill(super::texts::REPORT_HEAD, &[("line", &line.to_string()), ("col", &col.to_string())]),
        None => include_str!("res/texts/hint_prefix.txt").to_string(),
    };
    let shape = fill(include_str!("res/texts/hint_shape.txt"), &[("skeleton", &skeleton)]);
    let write = match rewritten {
        Some(w) => w.to_string(),
        None => shape.clone(),
    };
    let reason = fill(reason, &[("form", form), ("done", &done)]);
    let note = fill(include_str!("res/texts/hint_form.txt"), &[("form", form), ("skeleton", &skeleton)]);
    let block = defang(g, fantastic_bundle::py_strip(block));
    fill(
        fault.text(),
        &[("head", &head), ("reason", &reason), ("shape", &shape), ("write", &write), ("form", &note), ("block", &block)],
    )
}
