//! THE CALL-FAULT HINTER (#1159): one set of call faults ([`Fault`]), each with one text file
//! (`res/texts/hint_*.txt`) that opens with the same head, and every piece of call syntax in
//! a hint a FILLER the chat's dialect writes: the form's name, the shape to write, `done`,
//! the model's own call rewritten whole. The texts hold no literal JSON or XML, so a hint is
//! rendered once and a JSON chat and an XML chat are told the same things.
//!
//! Four faults are the answer's, not one call's: no call, a repeated call, the thinking
//! cut and calls written after the answer's end. Their notes hold no block and no position, and go out through [`note`].

use super::fill;
use crate::dialect::{Call, Dialect, Say};
use crate::tool_parse::defang;
use serde_json::{Map, Value};

/// A call that cannot run, by what is wrong with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Fault {
    /// The body of the call is not readable: its syntax or its parameters.
    BrokenBody,
    /// The call reads and its opener is missing or written wrong.
    Opener,
    /// The call is cut off before its end.
    Unclosed,
    /// The call names a tool and holds no arguments, or holds arguments and no tool.
    NoArguments,
    /// The call is written in another call form.
    OtherForm,
    /// The call names no tool of the chat.
    NotATool,
    /// The call names a tool and its arguments are refused.
    Arguments,
    /// A call's arguments written with no call around them.
    BareArguments,
    /// A call written inside a wrapper marker of the form.
    Wrapped,
    /// A wrapper marker left open around no call.
    WrapperOnly,
    /// The answer holds no call.
    NoCall,
    /// The answer wrote the same call several times in a row.
    Repeat,
    /// The answer's thinking passed its budget and was cut.
    ThinkingCut,
    /// The answer wrote calls after the `done` or `stop` it ends at.
    AfterDone,
}

impl Fault {
    /// Every fault, in declaration order.
    #[cfg(test)]
    pub(crate) const ALL: [Fault; 14] = [
        Fault::BrokenBody,
        Fault::Opener,
        Fault::Unclosed,
        Fault::NoArguments,
        Fault::OtherForm,
        Fault::NotATool,
        Fault::Arguments,
        Fault::BareArguments,
        Fault::Wrapped,
        Fault::WrapperOnly,
        Fault::NoCall,
        Fault::Repeat,
        Fault::ThinkingCut,
        Fault::AfterDone,
    ];

    /// Whether the fault is the answer's, not one call's: its note holds no block.
    #[cfg(test)]
    pub(crate) fn is_note(self) -> bool {
        matches!(
            self,
            Self::NoCall | Self::Repeat | Self::ThinkingCut | Self::AfterDone
        )
    }

    /// The fault's id.
    #[cfg(test)]
    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::BrokenBody => "broken_body",
            Self::Opener => "opener",
            Self::Unclosed => "unclosed",
            Self::NoArguments => "no_arguments",
            Self::OtherForm => "other_form",
            Self::NotATool => "not_a_tool",
            Self::Arguments => "arguments",
            Self::BareArguments => "bare_arguments",
            Self::Wrapped => "wrapped",
            Self::WrapperOnly => "wrapper_only",
            Self::NoCall => "no_call",
            Self::Repeat => "repeat",
            Self::ThinkingCut => "thinking_cut",
            Self::AfterDone => "after_done",
        }
    }

    /// The fault's text.
    pub(crate) fn text(self) -> &'static str {
        match self {
            Self::BrokenBody => include_str!("res/texts/hint_broken_body.txt"),
            Self::Opener => include_str!("res/texts/hint_opener.txt"),
            Self::Unclosed => include_str!("res/texts/hint_unclosed.txt"),
            Self::NoArguments => include_str!("res/texts/hint_no_arguments.txt"),
            Self::OtherForm => include_str!("res/texts/hint_other_form.txt"),
            Self::NotATool => include_str!("res/texts/hint_not_a_tool.txt"),
            Self::Arguments => include_str!("res/texts/hint_arguments.txt"),
            Self::BareArguments => include_str!("res/texts/hint_bare_arguments.txt"),
            Self::Wrapped => include_str!("res/texts/hint_wrapped.txt"),
            Self::WrapperOnly => include_str!("res/texts/hint_wrapper_only.txt"),
            Self::NoCall => super::texts::texts(super::Section::NoCall),
            Self::Repeat => super::NOTICE_REPEAT,
            Self::ThinkingCut => super::NOTICE_THINKING_CUT,
            Self::AfterDone => include_str!("res/texts/hint_after_done.txt"),
        }
    }

    /// The fault of a call [`crate::tool_parse::from_call::tool_call`] refused: no tool of
    /// the grammar is named, or one is and its arguments are not accepted.
    pub(crate) fn of_refusal(g: &crate::grammar::Grammar, call: &Call) -> Self {
        if g.tool_id(&call.name).is_none() {
            Self::NotATool
        } else {
            Self::Arguments
        }
    }

    /// The fault a parser's reason is: its own texts name the unclosed call and the call
    /// with no arguments.
    pub(crate) fn of_reason(reason: &str) -> Self {
        use super::texts::{
            FAULT_CUT, FAULT_NO_ARGUMENTS, FAULT_NO_OPENER, FAULT_NO_TOOL, FAULT_OPENER_WRONG,
        };
        // a filled text is known by what stands after its last hole
        let filled = |text: &str| {
            text.rsplit_once('}')
                .is_some_and(|(_, tail)| reason.ends_with(tail))
        };
        if reason == FAULT_CUT {
            Self::Unclosed
        } else if reason == FAULT_NO_ARGUMENTS || reason == FAULT_NO_TOOL {
            Self::NoArguments
        } else if filled(FAULT_NO_OPENER) || filled(FAULT_OPENER_WRONG) {
            Self::Opener
        } else {
            Self::BrokenBody
        }
    }
}

/// The call a report shows when the model's own cannot be read: a send, its target and its
/// verb the placeholders of `res/texts/hint_skeleton.json`.
pub(crate) fn skeleton_call(d: &Dialect) -> Call {
    let g = d.grammar;
    let holes: Value = serde_json::from_str(include_str!("res/texts/hint_skeleton.json"))
        .expect("the skeleton resource is JSON");
    let hole = |k: &str| holes.get(k).cloned().unwrap_or(Value::Null);
    let mut routing = Map::new();
    routing.insert(g.route("target_id").into(), hole("target"));
    let mut payload = Map::new();
    payload.insert("type".into(), hole("verb"));
    let mut args = Map::new();
    args.insert(g.key("routing").into(), Value::Object(routing));
    args.insert(g.key("payload").into(), Value::Object(payload));
    Call {
        name: g.tool("send").into(),
        arguments: Value::Object(args),
    }
}

/// The shape a refused call is told to write instead, when it is not a send: a `stop` is
/// written with its reason in the hole of `res/texts/hint_skeleton.json`.
pub(crate) fn shape_of(d: &Dialect, call: &Call) -> Option<String> {
    let g = d.grammar;
    if g.tool_id(&call.name) != Some("stop") {
        return None;
    }
    let holes: Value = serde_json::from_str(include_str!("res/texts/hint_skeleton.json"))
        .expect("the skeleton resource is JSON");
    let mut args = Map::new();
    args.insert(
        "reason".into(),
        holes.get("reason").cloned().unwrap_or(Value::Null),
    );
    let stop = written(
        d,
        &Call {
            name: g.tool("stop").into(),
            arguments: Value::Object(args),
        },
    );
    Some(fill(
        include_str!("res/texts/hint_shape.txt"),
        &[("skeleton", &stop)],
    ))
}

/// One call, written in `d`'s form; empty when its template refuses it (the refusal is the
/// pass's fault, recorded by the dialect layer).
pub(crate) fn written(d: &Dialect, call: &Call) -> String {
    match d.write(Say::Calls(std::slice::from_ref(call))) {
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
    let done = written(
        d,
        &Call {
            name: g.tool("done").into(),
            arguments: Value::Object(Map::new()),
        },
    );
    fill(reason, &[("form", d.form), ("done", &done)])
}

/// The note of a fault of the whole answer ([`Fault::is_note`]), its `fillers` filled and
/// written once in `d`'s form.
pub(crate) fn note(d: &Dialect, fault: Fault, fillers: &[(&str, &str)]) -> String {
    super::map::in_dialect(d, &fill(fault.text(), fillers))
}

/// The report of a call fault, written once in `d`'s form.
///
/// `reason` is what the reader said (its own text, with `{form}` and `{done}` still to
/// fill), `at` the 1-based line and column where the call starts, `block` the model's own
/// text of the call, shown whole and defanged, and `rewritten` its call written as `d`
/// writes it, when it can be read.
pub(crate) fn report(
    d: &Dialect,
    fault: Fault,
    reason: &str,
    at: Option<(usize, usize)>,
    block: &str,
    rewritten: Option<&str>,
) -> String {
    let g = d.grammar;
    let form = d.form;
    let skeleton = written(d, &skeleton_call(d));
    let done = written(
        d,
        &Call {
            name: g.tool("done").into(),
            arguments: Value::Object(Map::new()),
        },
    );
    let head = match at {
        Some((line, col)) => fill(
            super::texts::REPORT_HEAD,
            &[("line", &line.to_string()), ("col", &col.to_string())],
        ),
        None => include_str!("res/texts/hint_prefix.txt").to_string(),
    };
    let shape = fill(
        include_str!("res/texts/hint_shape.txt"),
        &[("skeleton", &skeleton)],
    );
    let write = match rewritten {
        Some(w) => w.to_string(),
        None => shape.clone(),
    };
    let reason = fill(reason, &[("form", form), ("done", &done)]);
    let note = fill(
        include_str!("res/texts/hint_form.txt"),
        &[("form", form), ("skeleton", &skeleton)],
    );
    let block = defang(g, fantastic_bundle::py_strip(block));
    fill(
        fault.text(),
        &[
            ("head", &head),
            ("reason", &reason),
            ("shape", &shape),
            ("write", &write),
            ("form", &note),
            ("done", &done),
            ("block", &block),
        ],
    )
}
