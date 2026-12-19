//! THE CALL-FAULT HINTER (#1159): every fault case in both forms tells the same things,
//! and a hint holds no call syntax of its own.

use super::hint::{report, Fault};
use super::read::read;
use super::{of, DEFAULT};
use crate::dialect::{by_id, DEFAULT_ID, XML_ID};
use crate::grammar::Grammar;

/// One call block of the form `id`, its `routing` parameter holding `routing` as written.
fn block(id: &str, routing: &str) -> String {
    let g = Grammar::shipped();
    if id == DEFAULT_ID {
        format!("{{\"name\":\"send\",\"arguments\":{{\"routing\":{routing}}}}}")
    } else {
        format!(
            "{}send{}\n{}routing{}{routing}{}\n{}",
            g.call_open(),
            g.name_close(),
            g.argument_open(),
            g.name_close(),
            g.argument_close(),
            g.call_close()
        )
    }
}

/// One call of the form `id` named `name`; its only argument, `payload` (XML) or the whole
/// arguments object (JSON), is `args`.
fn call_of(name: &str, args: &str, id: &str) -> String {
    let g = Grammar::shipped();
    if id == DEFAULT_ID {
        format!("{{\"name\":\"{name}\",\"arguments\":{args}}}")
    } else if name == "send" {
        format!(
            "{}send{}\n{}payload{}{args}{}\n{}",
            g.call_open(),
            g.name_close(),
            g.argument_open(),
            g.name_close(),
            g.argument_close(),
            g.call_close()
        )
    } else {
        format!(
            "{}{name}{}\n{}",
            g.call_open(),
            g.name_close(),
            g.call_close()
        )
    }
}

/// The call syntax of the other form: a JSON call object, or an XML call opener.
fn foreign_syntax(id: &str) -> &'static str {
    if id == DEFAULT_ID {
        Grammar::shipped().call_open()
    } else {
        "{\"name\""
    }
}

/// One fault case: how each form writes it.
struct Case {
    fault: Fault,
    json: String,
    xml: String,
}

fn cases() -> Vec<Case> {
    let g = Grammar::shipped();
    vec![
        // a body that is not readable: the routing is not JSON
        Case {
            fault: Fault::BrokenBody,
            json: block("json", "{target_id:\"f\"}"),
            xml: block("xml", "{target_id:\"f\"}"),
        },
        // a call of the other form: a JSON chat writes the XML block and the reverse
        Case {
            fault: Fault::OtherForm,
            json: block("xml", "{\"target_id\":\"f\"}"),
            xml: block("json", "{\"target_id\":\"f\"}"),
        },
        // an XML call cut before its closer; a JSON call cut is the quiet cut path, not re-asked
        Case {
            fault: Fault::Unclosed,
            json: String::new(),
            xml: format!("{}send{}\n", g.call_open(), g.name_close()),
        },
        // a call that names its tool and holds no arguments: only the JSON form can write it
        Case {
            fault: Fault::NoArguments,
            json: "{\"name\":\"send\"}".into(),
            xml: String::new(),
        },
        // a name that is no tool
        Case {
            fault: Fault::NotATool,
            json: call_of("nope", "{}", DEFAULT_ID),
            xml: call_of("nope", "{}", XML_ID),
        },
        // a send with no routing: the arguments are refused
        Case {
            fault: Fault::Arguments,
            json: call_of("send", "{\"payload\":{\"type\":\"reflect\"}}", DEFAULT_ID),
            xml: call_of("send", "{\"type\":\"reflect\"}", XML_ID),
        },
    ]
}

/// The words a fault's report opens with after the head: its own, up to the first filler.
fn lead(fault: Fault) -> String {
    let text = fault
        .text()
        .split_once("{head} ")
        .expect("a hint opens with the head")
        .1;
    text.split('{').next().expect("a lead").to_string()
}

#[test]
fn every_fault_in_both_forms_gives_the_same_fields() {
    let mut seen = 0;
    for case in cases() {
        for (id, raw) in [(DEFAULT_ID, &case.json), (XML_ID, &case.xml)] {
            if raw.is_empty() {
                continue;
            }
            seen += 1;
            let bad = read(raw, of(id))
                .bad
                .unwrap_or_else(|| panic!("{} / {id}: no report", case.fault.id()));
            let at = format!("{} / {id}: {bad}", case.fault.id());
            assert!(
                bad.starts_with("[malformed call — nothing ran]"),
                "the head: {at}"
            );
            if id == DEFAULT_ID || !matches!(case.fault, Fault::NotATool | Fault::Arguments) {
                assert!(bad.contains(" line 1, col "), "the position: {at}");
            }
            assert!(
                bad.contains(&lead(case.fault)),
                "the fault's own words: {at}"
            );
            assert!(
                bad.contains("\n\nyour block:\n"),
                "the model's block is shown: {at}"
            );
            assert!(
                !bad.contains(foreign_syntax(id)),
                "no syntax of the other form: {at}"
            );
            assert!(
                !bad.contains("{head}") && !bad.contains("{reason}") && !bad.contains("{form}"),
                "every filler is filled: {at}"
            );
            let form = if id == DEFAULT_ID {
                "JSON object"
            } else {
                "call block"
            };
            if case.fault != Fault::BrokenBody || id == DEFAULT_ID {
                assert!(
                    bad.contains("The shape: ") || bad.contains("write it as:"),
                    "a shape or the call rewritten: {at}"
                );
            }
            if case.fault == Fault::OtherForm {
                assert!(bad.contains(form), "the form is named: {at}");
            }
        }
    }
    assert_eq!(seen, 10);
}

#[test]
fn a_call_of_the_other_form_is_rewritten_whole_for_the_json_chat() {
    let raw = block("xml", "{\"target_id\":\"f\"}");
    let bad = read(&raw, of(DEFAULT)).bad.expect("reported");
    assert!(bad.contains("write it as:\n{\"name\":\"send\""), "{bad}");
}

#[test]
fn a_hint_holds_no_syntax_outside_a_filler() {
    let g = Grammar::shipped();
    for fault in Fault::ALL {
        let text = fault.text();
        for syntax in [
            "{\"",
            "\":",
            g.call_open(),
            g.call_close(),
            g.argument_open(),
        ] {
            assert!(
                !text.contains(syntax),
                "{}: `{syntax}` in the text",
                fault.id()
            );
        }
    }
    for text in [
        include_str!("res/texts/hint_shape.txt"),
        include_str!("res/texts/hint_form.txt"),
        include_str!("res/texts/hint_prefix.txt"),
        include_str!("res/texts/fault_cut.txt"),
        include_str!("res/texts/fault_blocks.txt"),
        include_str!("res/texts/fault_not_json.txt"),
        include_str!("res/texts/fault_no_arguments.txt"),
    ] {
        assert!(
            !text.contains("{\"") && !text.contains(g.call_open()),
            "{text}"
        );
    }
}

#[test]
fn a_report_of_each_form_holds_only_its_own_form() {
    for fault in Fault::ALL {
        for id in [DEFAULT_ID, XML_ID] {
            let d = by_id(id);
            let bad = report(
                d,
                fault,
                super::texts::FAULT_NO_ARGUMENTS,
                Some((1, 1)),
                "x",
                None,
            );
            assert!(
                !bad.contains(foreign_syntax(id)),
                "{} / {id}: {bad}",
                fault.id()
            );
        }
    }
}
