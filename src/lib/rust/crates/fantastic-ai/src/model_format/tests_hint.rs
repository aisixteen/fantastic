//! THE CALL-FAULT HINTER (#1159): every fault case in both forms tells the same things,
//! and a hint holds no call syntax of its own.

use super::hint::{note, report, Fault};
use super::read::read;
use super::{of, DEFAULT};
use crate::dialect::written::{closer, opener, NATIVE_ID};
use crate::dialect::{by_id, DEFAULT_ID, XML_ID};
use crate::grammar::Grammar;
use crate::tool_parse::calls_of;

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

/// A whole send of the form `id`.
fn send(id: &str) -> String {
    let g = Grammar::shipped();
    let (routing, payload) = ("{\"target_id\":\"f\"}", "{\"type\":\"reflect\"}");
    if id == DEFAULT_ID {
        format!(
            "{{\"name\":\"send\",\"arguments\":{{\"routing\":{routing},\"payload\":{payload}}}}}"
        )
    } else {
        format!(
            "{}send{}\n{}\n{}\n{}",
            g.call_open(),
            g.name_close(),
            param("routing", routing),
            param("payload", payload),
            g.call_close()
        )
    }
}

/// One parameter of the XML form.
fn param(key: &str, value: &str) -> String {
    let g = Grammar::shipped();
    format!(
        "{}{key}{}{value}{}",
        g.argument_open(),
        g.name_close(),
        g.argument_close()
    )
}

/// A send's arguments with no call around them, as the form `id` writes arguments.
fn bare(id: &str) -> String {
    let (routing, payload) = ("{\"target_id\":\"f\"}", "{\"type\":\"reflect\"}");
    if id == DEFAULT_ID {
        format!("{{\"routing\":{routing},\"payload\":{payload}}}")
    } else {
        format!(
            "{}\n{}\n{}",
            param("routing", routing),
            param("payload", payload),
            Grammar::shipped().call_close()
        )
    }
}

/// `inner` inside a wrapper marker of the form (a native dialect's call block).
fn wrapped(inner: &str) -> String {
    format!("{}\n{inner}\n{}", opener(NATIVE_ID), closer(NATIVE_ID))
}

/// The call syntax of the other form: a JSON call object, or an XML call opener.
fn foreign_syntax(id: &str) -> &'static str {
    if id == DEFAULT_ID {
        Grammar::shipped().call_open()
    } else {
        "{\"name\""
    }
}

/// One fault case: how each form writes it, and the words its report says.
struct Case {
    fault: Fault,
    json: String,
    xml: String,
    says: String,
}

fn cases() -> Vec<Case> {
    let g = Grammar::shipped();
    vec![
        // a body that is not readable: the routing is not JSON
        Case {
            fault: Fault::BrokenBody,
            json: block("json", "{target_id:\"f\"}"),
            xml: block("xml", "{target_id:\"f\"}"),
            says: lead(Fault::BrokenBody),
        },
        // a call of the other form: a JSON chat writes the XML block and the reverse
        Case {
            fault: Fault::OtherForm,
            json: block("xml", "{\"target_id\":\"f\"}"),
            xml: block("json", "{\"target_id\":\"f\"}"),
            says: super::texts::REPORT_OTHER_FORM.into(),
        },
        // an XML call cut before its closer; a JSON call cut is the quiet cut path, not re-asked
        Case {
            fault: Fault::Unclosed,
            json: String::new(),
            xml: format!("{}send{}\n", g.call_open(), g.name_close()),
            says: lead(Fault::Unclosed),
        },
        // a call that names its tool and holds no arguments: only the JSON form can write it
        Case {
            fault: Fault::NoArguments,
            json: "{\"name\":\"send\"}".into(),
            xml: String::new(),
            says: lead(Fault::NoArguments),
        },
        // a name that is no tool
        Case {
            fault: Fault::NotATool,
            json: call_of("nope", "{}", DEFAULT_ID),
            xml: call_of("nope", "{}", XML_ID),
            says: lead(Fault::NotATool),
        },
        // a send with no routing: the arguments are refused
        // send's arguments with no call around them
        Case {
            fault: Fault::BareArguments,
            json: bare(DEFAULT_ID),
            xml: bare(XML_ID),
            says: lead(Fault::BareArguments),
        },
        // a whole call inside a wrapper marker
        Case {
            fault: Fault::Wrapped,
            json: wrapped(&send(DEFAULT_ID)),
            xml: wrapped(&send(XML_ID)),
            says: super::texts::REPORT_WRAPPED.into(),
        },
        // a wrapper marker left open around no call
        Case {
            fault: Fault::WrapperOnly,
            json: format!("{}\n", opener(NATIVE_ID)),
            xml: format!("{}\n", opener(NATIVE_ID)),
            says: format!("`{}` holds no call", opener(NATIVE_ID)),
        },
        Case {
            fault: Fault::Arguments,
            json: call_of("send", "{\"payload\":{\"type\":\"reflect\"}}", DEFAULT_ID),
            xml: call_of("send", "{\"type\":\"reflect\"}", XML_ID),
            says: lead(Fault::Arguments),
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
            assert!(bad.contains(&case.says), "the fault's own words: {at}");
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
    assert_eq!(seen, 16);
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
    for fault in Fault::ALL.into_iter().filter(|f| !f.is_note()) {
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

/// The faults of the whole answer: one note, the same in both forms, holding no syntax of
/// either.
#[test]
fn a_note_reads_the_same_in_both_forms() {
    for fault in Fault::ALL.into_iter().filter(|f| f.is_note()) {
        let fillers = [
            ("name", "send"),
            ("count", "3"),
            ("budget", "10"),
            ("n", "2"),
        ];
        let (json, xml) = (
            note(by_id(DEFAULT_ID), fault, &fillers),
            note(by_id(XML_ID), fault, &fillers),
        );
        assert_eq!(json, xml, "{}", fault.id());
        assert!(
            !json.is_empty() && !json.contains('{'),
            "{}: {json}",
            fault.id()
        );
    }
}

/// An XML chat's call inside a wrapper is held back and told, as a JSON chat's is; a whole
/// call beside it runs.
#[test]
fn an_xml_call_inside_a_wrapper_is_held_back_like_a_json_one() {
    let g = Grammar::shipped();
    let alone = read(&wrapped(&send(XML_ID)), of(XML_ID));
    assert!(calls_of(g, &alone.text).is_empty(), "{}", alone.text);
    let bad = alone.bad.expect("told");
    assert!(bad.contains(super::texts::REPORT_WRAPPED), "{bad}");
    assert!(bad.contains("write it as:\n"), "{bad}");
    let beside = read(
        &format!("{}\n{}", wrapped(&send(XML_ID)), send(XML_ID)),
        of(XML_ID),
    );
    let names: Vec<String> = calls_of(g, &beside.text)
        .into_iter()
        .map(|c| c.name)
        .collect();
    assert_eq!(names, ["send"], "{}", beside.text);
    let slips = beside.slips.expect("told beside the call that ran");
    assert!(slips.contains(super::texts::REPORT_WRAPPED), "{slips}");
    // told once: the wrapper's opener is no wrapper of no call
    assert_eq!(slips.matches("holds no call").count(), 0, "{slips}");
}

/// Calls written after the `done` an answer ends at are cut, as #947 set, and the note
/// that tells them reads the same in both forms.
#[test]
fn calls_after_done_are_told_the_same_in_both_forms() {
    let g = Grammar::shipped();
    let mut notes = Vec::new();
    for id in [DEFAULT_ID, XML_ID] {
        let done = if id == DEFAULT_ID {
            "{\"name\":\"done\",\"arguments\":{}}".to_string()
        } else {
            format!(
                "{}done{}\n{}",
                g.call_open(),
                g.name_close(),
                g.call_close()
            )
        };
        let raw = format!("{}\n{done}\n{}\n{}", send(id), send(id), done);
        let (kept, _) = super::end::settle(&raw, of(id));
        assert_eq!(
            calls_of(g, &read(kept, of(id)).text).len(),
            2,
            "{id}: the cut stays"
        );
        let (name, n) = super::end::after_terminal(&raw, of(id)).expect("calls after done");
        assert_eq!((name.as_str(), n), ("done", 2), "{id}");
        let told = note(
            by_id(id),
            Fault::AfterDone,
            &[("name", &name), ("n", &n.to_string())],
        );
        assert!(
            told.contains("the 2 call(s) written after it did not run"),
            "{id}: {told}"
        );
        notes.push(told);
        // an answer that ends at its done tells nothing
        assert_eq!(
            super::end::after_terminal(&format!("{}\n{done}", send(id)), of(id)),
            None
        );
    }
    assert_eq!(notes[0], notes[1]);
}
