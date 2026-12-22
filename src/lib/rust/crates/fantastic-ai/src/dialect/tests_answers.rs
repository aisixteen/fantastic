//! ANSWERS A MODEL WRITES (#1313), read in every declared dialect: whole, cut, broken, in
//! another form, beside code and thinking.

use serde_json::{json, Value};

use super::written::{
    calls_in, calls_said, closer, opener, read_in, send, xml_block, xml_open_of, xml_param,
    NATIVE_ID,
};
use super::{by_id, ids, Call, Dialect, Holds, Say, What, DEFAULT_ID, XML_ID};
use crate::grammar::Grammar;
use crate::model_format::read::{read, Read};

/// `check` of every declared id, each on a thread of its own; every failure is told.
fn of_each(check: impl Fn(&'static str) + Sync) {
    std::thread::scope(|s| {
        let runs: Vec<_> = ids()
            .into_iter()
            .map(|id| {
                (
                    id,
                    s.spawn({
                        let check = &check;
                        move || check(id)
                    }),
                )
            })
            .collect();
        let failed: Vec<String> = runs
            .into_iter()
            .filter_map(|(id, r)| {
                let e = r.join().err()?;
                let why = e.downcast_ref::<String>().cloned();
                Some(format!("{id}: {}", why.unwrap_or_else(|| "failed".into())))
            })
            .collect();
        assert!(failed.is_empty(), "{}", failed.join("\n\n"));
    });
}

fn answer(id: &str, text: &str) -> Read {
    read(text, crate::model_format::of(id))
}

/// The calls a stored answer runs.
fn runs(r: &Read) -> Vec<Value> {
    crate::tool_parse::calls_of(Grammar::shipped(), &r.text)
        .iter()
        .map(|c| c.arguments["payload"]["path"].clone())
        .collect()
}

/// EVERY PREFIX of a call is a call still coming: nothing runs before all of it is there, and
/// nothing is told as broken.
#[test]
fn every_prefix_of_a_call_is_open() {
    let call = Call {
        name: "send".into(),
        arguments: json!({"routing": {"target_id": "files"},
            "payload": {"type": "edit", "path": "a <b>", "edits": [{"old": "x\n", "new": null}]}}),
    };
    of_each(|id| {
        let d = by_id(id);
        let whole = format!(
            "Ok.\n{}",
            calls_in(d, std::slice::from_ref(&call)).expect("written")
        );
        let want = calls_said(id, std::slice::from_ref(&call));
        for (at, _) in whole.char_indices() {
            for p in d.read(&whole[..at]) {
                match p.what {
                    What::Fault(why, _) => panic!("{why} at {:?}", &whole[..at]),
                    // the end of a section of calls says no more of the call in it
                    What::Calls(c) => assert_eq!(c, want, "{:?}", &whole[..at]),
                    _ => {}
                }
            }
        }
        assert_eq!(read_in(d, &whole).expect("whole").1, want);
    });
}

/// A BROKEN CALL IS TOLD, by its line and column; the good ones around it run.
#[test]
fn a_broken_call_is_told_and_the_good_ones_run() {
    of_each(|id| {
        let read_of = |path: &str| send(id, "files", json!({"type": "read", "path": path}));
        let good = read_of("one");
        let broken = {
            let t = read_of("bad");
            let at = t.find("target_id").expect("the target");
            let end = at + "target_id".len();
            let after = t[end..].chars().next().expect("a mark").len_utf8();
            format!("{}target_id{}", &t[..at - 1], &t[end + after..])
        };
        // the same with a name no tool has
        let unknown = read_of("bad").replace("send", "sendd");
        for bad in [broken, unknown] {
            let r = answer(
                id,
                &format!("Ok.\n{good}\nThen\n{bad}\nand\n{}\n", read_of("two")),
            );
            let line = 3 + good.lines().count();
            assert_eq!(runs(&r), [json!("one"), json!("two")], "{bad}\n{r:?}");
            let told = r
                .slips
                .clone()
                .unwrap_or_else(|| panic!("not told: {bad}\n{r:?}"));
            assert!(
                told.contains(&format!("line {line}, col ")),
                "line {line}: {told}"
            );
        }
    });
}

/// WHAT A CALL CARRIES CHANGES NOTHING FOR THE NEXT: after a body with an odd number of
/// fences, backticks or thinking marks the next call runs. A call shown in code does not.
#[test]
fn a_body_with_odd_marks_hides_no_call_and_code_shows_one() {
    of_each(|id| {
        let next = send(id, "files", json!({"type": "read", "path": "next"}));
        for body in [
            "```\ncode",
            "a ` b",
            "<think>",
            "x </think> y",
            "```a\n`<think>\n~~~",
        ] {
            let first = send(
                id,
                "files",
                json!({"type": "write", "path": "first", "bytes": body}),
            );
            for text in [
                format!("{first}\n{next}"),
                format!("Ok.\n{first}\n\nAnd:\n{next}"),
            ] {
                let r = answer(id, &text);
                assert_eq!(runs(&r), [json!("first"), json!("next")], "{body:?}: {r:?}");
                assert_eq!((r.bad, r.slips), (None, None), "{body:?}");
            }
        }
        let r = answer(id, &format!("Like this:\n```\n{next}\n```\nThat is all."));
        assert!(runs(&r).is_empty(), "{r:?}");
        assert_eq!(r.bad, None);
    });
}

/// A CALL IN ANOTHER DIALECT is told, written again in the chat's own; it does not run.
#[test]
fn a_call_in_another_dialect_is_told_in_the_chats() {
    let call = Call {
        name: "send".into(),
        arguments: json!({"routing": {"target_id": "files"}, "payload": {"type": "read", "path": "a.md"}}),
    };
    of_each(|id| {
        let d = by_id(id);
        let right = calls_said(id, std::slice::from_ref(&call));
        for other in ids() {
            let text = calls_in(by_id(other), std::slice::from_ref(&call)).expect("written");
            // families that write alike read each other's
            let reads = d
                .read(&text)
                .into_iter()
                .any(|p| p.within.is_none() && matches!(p.what, What::Calls(c) if c == right));
            if reads {
                let r = answer(id, &text);
                assert_eq!(runs(&r), [json!("a.md")], "{other}: {r:?} {text}");
                continue;
            }
            let r = answer(id, &format!("Ok.\n{text}"));
            assert!(runs(&r).is_empty(), "{other}: {r:?}");
            let told = r
                .bad
                .clone()
                .unwrap_or_else(|| panic!("{other} not told: {r:?}"));
            let form = told.split("write it as:\n").nth(1).unwrap_or_default();
            let shown = d.read(form).into_iter().find_map(|p| match p.what {
                What::Calls(c) => Some(c),
                _ => None,
            });
            assert_eq!(shown.as_ref(), Some(&right), "{other}: {told}");
        }
    });
}

/// A RISKY COMMAND is not shown ready to run in the report of a call that did not.
#[test]
fn a_risky_command_is_hidden_in_a_report() {
    of_each(|id| {
        let d = by_id(id);
        let call = Call {
            name: "send".into(),
            arguments: json!({"routing": {"title": "clean"},
                "payload": {"type": "run", "command": "rm", "args": ["-rf", "/tmp/x"]}}),
        };
        let r = answer(id, &calls_in(d, &[call]).expect("written"));
        let told = r.bad.clone().unwrap_or_else(|| panic!("not told: {r:?}"));
        assert!(!told.contains("-rf") && !told.contains("/tmp/x"), "{told}");
        assert!(told.contains("LEFT OUT"), "{told}");
    });
}

/// WHAT A MODEL IS SHOWN OF VALUES is in its form alone: no JSON where the form has none.
#[test]
fn a_form_of_its_own_shows_no_json() {
    let v = json!({"error": "no", "at": [1, {"b": null}], "none": []});
    for id in ids() {
        let d: &Dialect = by_id(id);
        if matches!(d.holds, Holds::Json | Holds::Texts) {
            continue;
        }
        let text = d.value(&v);
        assert!(!text.contains("\":"), "{id}: {text}");
        // one family's own template puts the JSON of a reply in its frame
        if d.holds == Holds::Notation || id == XML_ID {
            let text = d.write(Say::Reply(&v)).expect("a reply");
            assert!(!text.contains("\":"), "{id}: {text}");
        }
    }
}

// ─── our form `xml`: its faults, its empties, its size ───────────────────────

/// F1–F7, one table: what is written, and the words of the fault beside its place.
#[test]
fn xml_tells_each_fault_by_its_path() {
    let g = Grammar::shipped();
    let p = |k: &str, v: &str| xml_param(k, v);
    let routing = p("routing", &p("target_id", "files"));
    let payload = |inner: &str| {
        xml_block(
            "send",
            &[("routing", &p("target_id", "files")), ("payload", inner)],
        )
    };
    let close = g.argument_close();
    let item = |v: &str| format!("{}{v}{}", g.item_open(), g.item_close());
    let next = send(XML_ID, "files", json!({"type": "read", "path": "next"}));
    let open_of = |k: &str| p(k, "").trim_end_matches(close).to_string();
    let single = open_of("path").replace('"', "'");
    let cases: Vec<(&str, String, Vec<String>)> = vec![
        (
            "F1",
            format!(
                "{}\n{routing}\n{}{}\n{}",
                xml_open_of("send"),
                open_of("payload"),
                open_of("path"),
                g.call_close()
            ),
            vec!["payload.path".into(), "never closes".into()],
        ),
        (
            "F2",
            payload(&format!(
                "{}\nloose words\n{}",
                p("type", "read"),
                p("path", "a")
            )),
            vec!["payload".into(), "loose words".into()],
        ),
        (
            "F3",
            payload(&format!("{}{}", p("path", "a"), p("path", "b"))),
            vec!["payload.path".into(), "twice".into()],
        ),
        (
            "F4",
            payload(&format!("{}{}", p("path", "a"), item("b"))),
            vec!["payload".into(), "both".into()],
        ),
        (
            "F5",
            payload(&format!("{single}a{close}")),
            vec!["cannot be read".into()],
        ),
        (
            "F6",
            payload(&format!("{}{close}", p("path", "a"))),
            vec!["closes nothing".into()],
        ),
        (
            "F7",
            payload("{\"type\": \"read\", \"path\": \"a\"}"),
            vec!["payload".into(), "holds JSON".into()],
        ),
    ];
    for (name, bad, words) in cases {
        let r = answer(XML_ID, &format!("Ok.\n{bad}\n{next}"));
        // the next call is not swallowed
        assert_eq!(runs(&r), [json!("next")], "{name}: {r:?}");
        let told = r
            .slips
            .clone()
            .unwrap_or_else(|| panic!("{name} not told: {r:?}"));
        for w in words {
            assert!(told.contains(&w), "{name}: {w:?} not in {told}");
        }
        assert!(told.contains("line 2, col 1:"), "{name}: {told}");
    }
}

/// EMPTY, NULL, AND WHAT THEY ARE FOR EACH TYPE (section 3.4 of #1313), read by the entry of
/// the agent called.
#[test]
fn xml_empty_and_null_reach_the_entry_as_declared() {
    let schema = json!({"type": "object", "properties": {
        "text": {"type": ["string", "null"]}, "list": {"type": ["array", "null"], "items": {}},
        "object": {"type": ["object", "null"]}, "number": {"type": ["integer", "null"]},
        "yes": {"type": ["boolean", "null"]}}, "additionalProperties": false});
    let names = ["text", "list", "object", "number", "yes"];
    let given = |v: &Value| {
        let payload: Value = names
            .iter()
            .map(|k| ((*k).to_string(), v.clone()))
            .collect();
        let text = send(XML_ID, "a", payload);
        let (_, calls) = read_in(by_id(XML_ID), &text).expect("read");
        fantastic_kernel::verbs::validate("v", &schema, &calls[0].arguments["payload"])
    };
    let nulls = json!({"text": null, "list": null, "object": null, "number": null, "yes": null});
    assert_eq!(given(&Value::Null), Ok(nulls));
    let empties = json!({"text": "", "list": [], "object": {}, "number": null, "yes": null});
    assert_eq!(given(&json!("")), Ok(empties));
    // a payload with nothing in it is an empty object
    let none = answer(
        XML_ID,
        &xml_block(
            "send",
            &[("routing", &xml_param("target_id", "a")), ("payload", "")],
        ),
    );
    assert_eq!((none.bad, none.slips), (None, None));
}

/// ONE PASS over a big body: twice the size takes about twice the time, a megabyte of the
/// form's own markup far less than a second a step.
#[test]
fn xml_reads_a_megabyte_in_one_pass() {
    let d = by_id(XML_ID);
    let line = "a < b && c ``` `x` &lt; </parameter> <think> line of code\n";
    let time = |bytes: usize| {
        let body = line.repeat(bytes / line.len());
        let text = send(XML_ID, "files", json!({"type": "write", "bytes": body}));
        (0..3)
            .map(|_| {
                let t = std::time::Instant::now();
                let got = read_in(d, &text).expect("read").1;
                let took = t.elapsed();
                assert_eq!(got[0].arguments["payload"]["bytes"], json!(body));
                took
            })
            .min()
            .expect("three runs")
    };
    let (small, big) = (time(1 << 18), time(1 << 20));
    assert!(big < small * 12, "4 times the size: {small:?} then {big:?}");
}

/// A MARKER LEFT OPEN after a good call is told in the form that stores the answer as it is:
/// kept, it would refuse every later request of the chat.
#[test]
fn a_marker_left_open_after_a_good_call_is_told() {
    let good = send(DEFAULT_ID, "files", json!({"type": "read", "path": "one"}));
    let r = answer(DEFAULT_ID, &format!("{good}\n{}\n", opener(NATIVE_ID)));
    let told = r.bad.clone().unwrap_or_else(|| panic!("not told: {r:?}"));
    assert!(
        told.contains("line 2, col 1: ") && told.contains("holds no call"),
        "{told}"
    );
}

/// A FORGOTTEN CLOSER SWALLOWS NO CALL: the broken one ends where the next opens, or at its
/// own closer when a text of it names the opener of a call. A whole call in a text not yet
/// closed is that text's.
#[test]
fn xml_a_call_that_never_closes_ends_before_the_next() {
    let g = Grammar::shipped();
    let read_of = |path: &str| send(XML_ID, "files", json!({"type": "read", "path": path}));
    let (one, two, three) = (read_of("one"), read_of("two"), read_of("three"));
    let unclosed = read_of("bad").trim_end_matches(g.call_close()).to_string();
    let mention = read_of("bad").replace("bad", &format!("the tag {} opens one", g.call_open()));
    for bad in [&unclosed, &mention] {
        let r = answer(XML_ID, &format!("{one}\n{bad}\n{two}\n{three}\n"));
        assert_eq!(
            runs(&r),
            [json!("one"), json!("two"), json!("three")],
            "{bad}\n{r:?}"
        );
        let told = r.slips.clone().unwrap_or_else(|| panic!("not told: {r:?}"));
        assert!(told.contains("never closes"), "{told}");
        assert!(!told.contains("two"), "only the bad one is shown: {told}");
    }
    // still coming: what its text quotes is no call
    let whole = read_of("bad").replace("bad", &format!("like {two}\nand {three}\n"));
    let coming = &whole[..whole.find(&three).expect("the second one") + three.len()];
    for text in [whole.as_str(), coming] {
        assert!(runs(&answer(XML_ID, text)).is_empty(), "{text}");
    }
    // nor is what a value quotes after a named value of its own, or after a broken call
    let named = by_id(XML_ID).value(&json!({"a": "1"}));
    let mention = format!("the tag {} opens one", g.call_open());
    let broken = two.replace(g.call_close(), &format!("text {}", g.call_close()));
    let broken_early = two.replacen(g.argument_open(), &format!("text {}", g.argument_open()), 1);
    for quoted in [
        format!("{named}\n{two}\n"),
        format!("{named}\n{two}\n{mention}"),
        format!("{mention}\n{broken}\n{two}\n"),
        format!("{mention}\n{broken_early}\n{two}\n"),
    ] {
        let whole = read_of("bad").replace("bad", &quoted);
        let coming = &whole[..whole.rfind(&two).expect("the quoted one") + two.len()];
        assert!(runs(&answer(XML_ID, coming)).is_empty(), "{coming}");
        let r = answer(XML_ID, &format!("{whole}\n{three}"));
        assert!(runs(&r).iter().all(|p| p == "three"), "{whole}\n{r:?}");
        assert!(r.bad.is_some() || r.slips.is_some(), "not told: {r:?}");
    }
    let whole = read_of("bad").replace("bad", &format!("{named}\n{two}\n"));
    let r = answer(XML_ID, &format!("{whole}\n{three}"));
    assert_eq!(runs(&r), [json!("three")], "{r:?}");
    // a closed call whose text names an opener and quotes a whole call hides no call after it
    for quoted in [format!("{mention}\n{two}\n"), format!("{two}\n{mention}\n")] {
        let whole = read_of("bad").replace("bad", &quoted);
        let r = answer(XML_ID, &format!("{one}\n{whole}\n{three}"));
        assert_eq!(runs(&r), [json!("one"), json!("three")], "{whole}\n{r:?}");
        assert!(r.slips.is_some(), "not told: {r:?}");
    }
}

/// WHAT STANDS AFTER A CALL CHANGES NOTHING OF WHAT IS TOLD OF IT: a call that ended is no cut
/// call when its end is the answer's last text, whichever character of it was left out.
#[test]
fn a_broken_call_is_told_alike_at_the_end_of_an_answer() {
    of_each(|id| {
        let call = send(id, "files", json!({"type": "read", "path": "one"}));
        let inside = opener(id).len()..call.len() - closer(id).len();
        for (at, c) in call.char_indices().filter(|(i, _)| inside.contains(i)) {
            let bad = format!("{}{}", &call[..at], &call[at + c.len_utf8()..]);
            let told = |after: &str| {
                let r = answer(id, &format!("{bad}{after}"));
                (runs(&r), r.open, r.bad)
            };
            assert_eq!(told(""), told("\n"), "{bad}");
        }
    });
}

/// THE END OF A CALL WITH NO CALL BEFORE IT is told each time, alone or beside a call that
/// runs, and never kept in what is stored beside one. Shown in code it is text.
#[test]
fn a_closer_that_closes_nothing_is_told() {
    of_each(|id| {
        let closers = by_id(id).blocks().map_or(Vec::new(), |b| b.closers.clone());
        let good = send(id, "files", json!({"type": "read", "path": "one"}));
        for c in closers {
            for text in [
                format!("Ok.{c}\n{good}"),
                format!("Ok.\n{c}\n{c}\nThen\n{good}"),
                format!("{good}\n{c}\n"),
            ] {
                let r = answer(id, &text);
                assert_eq!(runs(&r), [json!("one")], "{text}\n{r:?}");
                assert!(r.slips.is_some(), "not told: {text}\n{r:?}");
                assert!(!r.text.contains(c), "kept: {text}\n{r:?}");
            }
            let r = answer(id, &format!("Ok.\n{c}\n"));
            assert!(r.bad.is_some(), "not told: {c}\n{r:?}");
            let r = answer(id, &format!("The tag `{c}` ends one.\n{good}"));
            assert_eq!((runs(&r), r.slips), (vec![json!("one")], None), "{c}");
        }
    });
}

/// A CALL WITH NO OPENER runs when its own closer follows it, alone, beside others and as the
/// answer's end, and the missing opener is told; with no closer either it is text of another
/// form, told and not run.
#[test]
fn a_whole_call_with_no_opener_runs_and_the_opener_is_told() {
    let mut held = 0;
    for id in ids() {
        let ours = |name: &str, arguments: Value| {
            let call = Call {
                name: name.into(),
                arguments,
            };
            super::render_one(Grammar::shipped(), &call)
        };
        let to = |p: &str| json!({"type": "read", "path": p});
        let one = ours(
            "send",
            json!({"routing": {"target_id": "files"}, "payload": to("one")}),
        );
        let good = send(id, "files", to("one"));
        let Some((open, close)) = good.split_once(&one) else {
            continue;
        };
        if open.trim().is_empty() || close.trim().is_empty() {
            continue;
        }
        held += 1;
        let two = send(id, "files", to("two"));
        // the opener left out whole, or begun
        let begun = open.trim_end();
        for head in ["", &begun[..begun.len() - 1]] {
            let bad = format!("{head}{one}{close}");
            for (text, want) in [
                (bad.clone(), vec!["one"]),
                (format!("Look first.{bad}"), vec!["one"]),
                (
                    format!("Look first.\n{bad}\nThen.\n{two}"),
                    vec!["one", "two"],
                ),
                (format!("{two}\n{bad}"), vec!["two", "one"]),
            ] {
                let r = answer(id, &text);
                assert_eq!(runs(&r), want, "{id}: {text}\n{r:?}");
                assert!(r.bad.is_none(), "{id}: {text}\n{r:?}");
                let told = r.slips.clone().unwrap_or_else(|| panic!("{id}: not told"));
                let why = if head.is_empty() {
                    crate::model_format::fill(
                        crate::model_format::texts::FAULT_NO_OPENER,
                        &[("tag", begun)],
                    )
                } else {
                    crate::model_format::fill(
                        crate::model_format::texts::FAULT_OPENER_WRONG,
                        &[("wrote", head), ("tag", begun)],
                    )
                };
                assert!(told.contains(&why), "{id}: {told}");
                assert!(!r.text.contains(close), "{id}: kept: {}", r.text);
                assert!(
                    !r.text.contains(&begun[..begun.len() - 1]),
                    "{id}: {}",
                    r.text
                );
            }
        }
        // it ends the answer as one with its opener does
        let text = format!("Done.\n{}{close}\nmore", ours("done", json!({})));
        let (kept, _) = crate::model_format::end::settle(&text, crate::model_format::of(id));
        assert!(kept.ends_with(close), "{id}: {kept}");
        let r = answer(id, kept);
        assert!(r.bad.is_none() && r.slips.is_some(), "{id}: {r:?}");
        // shown in code it is code; with no closer it is no block of this form
        let r = answer(id, &format!("```\n{one}{close}\n```\n{two}"));
        assert_eq!((runs(&r), r.slips), (vec![json!("two")], None), "{id}");
        assert!(answer(id, &one).bad.is_some(), "{id}");
    }
    assert!(held > 0);
}

/// AN OPENER WITH ANOTHER MARK FOR ITS LAST CHAR (`<call=`) is told as what it is, its call
/// runs with every value as written, code in it too, and nothing of the mark is stored: a
/// stored one is written again by the model that reads it.
#[test]
fn a_call_behind_a_wrong_opener_runs_whole_and_the_mark_is_not_stored() {
    let mut held = 0;
    for id in ids() {
        let shown = "exact: `call` and\n```\ncode\n```\n~~~ `";
        let ours = |path: &str| {
            let call = Call {
                name: "send".into(),
                arguments: json!({"routing": {"target_id": "files"},
                    "payload": {"type": "write", "path": path, "bytes": shown}}),
            };
            super::render_one(Grammar::shipped(), &call)
        };
        let payload = |p: &str| json!({"type": "write", "path": p, "bytes": shown});
        let good = send(id, "files", payload("good"));
        let Some((open, close)) = good.split_once(&ours("good")) else {
            continue;
        };
        let (open, close) = (open.trim(), close.trim());
        if open.len() < 4 || close.is_empty() {
            continue;
        }
        held += 1;
        let wrong = format!("{}=", &open[..open.len() - 1]);
        let (one, two) = (ours("one"), ours("two"));
        let texts = [
            (
                format!("Look.\n{wrong}{one}{close}\n{wrong}{two}{close}"),
                vec!["one", "two"],
            ),
            (
                format!("Look.\n{wrong}{one}{close}\n{good}"),
                vec!["one", "good"],
            ),
            // the first never closes: it does not run, and its mark goes with it
            (
                format!("Look.\n{wrong}{one}\n{wrong}{two}{close}"),
                vec!["two"],
            ),
        ];
        for (text, want) in texts {
            let r = answer(id, &text);
            assert_eq!(runs(&r), want, "{id}: {text}\n{r:?}");
            for c in crate::tool_parse::calls_of(Grammar::shipped(), &r.text) {
                assert_eq!(c.arguments["payload"]["bytes"], shown, "{id}: {text}");
            }
            assert!(!r.text.contains(&wrong), "{id}: kept: {}", r.text);
            let told = r.slips.unwrap_or_else(|| panic!("{id}: not told"));
            let why = crate::model_format::fill(
                crate::model_format::texts::FAULT_OPENER_WRONG,
                &[("wrote", &wrong), ("tag", open)],
            );
            assert!(told.contains(&why), "{id}: {told}");
        }
    }
    assert!(held > 0);
}

/// AN ARGUMENT THAT NEVER CLOSES is told, never left out of the call; so are two calls in one
/// block, never made one.
#[test]
fn a_family_of_texts_drops_no_argument_and_joins_no_calls() {
    of_each(|id| {
        let d = by_id(id);
        if d.holds != Holds::Texts {
            return;
        }
        let read_of = |path: &str| send(id, "files", json!({"type": "read", "path": path}));
        let next = read_of("next");
        let bad = read_of("bad");
        // the tag after the last argument's JSON closes it
        let end = bad.rfind('}').expect("the payload") + 1;
        let shut = end + bad[end..].find('>').expect("its closer") + 1;
        let unclosed = format!("{}{}", &bad[..end], &bad[shut..]);
        let mut cases = vec![(unclosed, "never closes")];
        if closer(id) == closer(NATIVE_ID) && opener(id) == opener(NATIVE_ID) {
            let joined = format!(
                "{}{}",
                read_of("one").trim_end_matches(&closer(id)),
                read_of("two").trim_start_matches(&opener(id))
            );
            cases.push((joined, "only 1 of 2 call blocks"));
        }
        for (bad, why) in cases {
            let r = answer(id, &format!("{bad}\n{next}"));
            assert_eq!(runs(&r), [json!("next")], "{bad}\n{r:?}");
            let told = r.slips.clone().unwrap_or_else(|| panic!("not told: {r:?}"));
            assert!(told.contains(why), "{told}");
        }
    });
}

/// A THINK CLOSER SHOWN IN CODE ends no thought: the calls before it run.
#[test]
fn a_think_closer_in_code_cancels_no_call() {
    of_each(|id| {
        let read_of = |path: &str| send(id, "files", json!({"type": "read", "path": path}));
        let shut = Grammar::shipped().think_close();
        for shown in [
            format!("how `{shut}` is read"),
            format!("this:\n```\n{shut}\n```"),
        ] {
            let r = answer(
                id,
                &format!("{}\nNow {shown}\n{}", read_of("one"), read_of("two")),
            );
            assert_eq!(runs(&r), [json!("one"), json!("two")], "{shown}: {r:?}");
        }
    });
}

/// Code the thought left open pairs with none of the answer's: its closer is a real one, so
/// the call before it is thinking and the one after it runs.
#[test]
fn code_a_thought_left_open_hides_no_closer() {
    of_each(|id| {
        let read_of = |path: &str| send(id, "files", json!({"type": "read", "path": path}));
        let shut = Grammar::shipped().think_close();
        let (one, two) = (read_of("one"), read_of("two"));
        for (thought, said) in [
            ("```\nlet x\n", "\n\nHere:\n```\nx\n```"),
            ("```\nlet x\n", "\n\nHere:\n```rust\nx\n```"),
            ("no, a ` tick ", " the `x`"),
        ] {
            let r = answer(id, &format!("I could {one}\n{thought}{shut}{said}\n{two}"));
            // the JSON form may ask for a call after an open fence again: told, never lost
            if id == "json" && r.bad.is_some() {
                continue;
            }
            // a call before a real closer runs in inkling, with or without code
            let ran = runs(&r);
            let ran = &ran[usize::from(id == "inkling" && ran.len() == 2)..];
            assert_eq!(ran, [json!("two")], "{thought}{said}: {r:?}");
            assert!(r.bad.is_none() && r.slips.is_none(), "{thought}: {r:?}");
        }
        // a mention stays one, whatever marks the call after it holds
        let ticks = read_of("a ` tick\n```\nopen");
        for shown in [
            format!("how `{shut}` is read"),
            format!("this:\n```\n{shut}\n```\nas\n```rust\nx\n```"),
        ] {
            let r = answer(id, &format!("{one}\nNow {shown}\n{ticks}"));
            assert_eq!(runs(&r).len(), 2, "{shown}: {r:?}");
        }
    });
}

/// A CALL WHOLE BUT ENDED ONCE TOO OFTEN: where a block holds our object as it is, the object
/// ends the call. It runs, what stands before the closer leaves the stored text, and the model
/// is told.
#[test]
fn a_whole_call_with_a_piece_too_many_at_its_end_runs_and_is_told() {
    let mut held = 0;
    for id in ids() {
        let args = |p: &str| json!({"routing": {"target_id": "files"}, "payload": {"type": "read", "path": p}});
        let read_of = |p: &str| send(id, "files", json!({"type": "read", "path": p}));
        let ours = |p: &str| {
            let call = Call {
                name: "send".into(),
                arguments: args(p),
            };
            super::render_one(Grammar::shipped(), &call)
        };
        let one = read_of("one }");
        let Some((open, close)) = one.split_once(&ours("one }")) else {
            continue;
        };
        if open.is_empty() || close.trim().is_empty() {
            continue;
        }
        held += 1;
        for over in ["}", "}}", " }\n", ">", "]"] {
            let bad = format!("{open}{}{over}{close}", ours("one }"));
            let r = answer(id, &format!("First.\n{bad}\nThen.\n{}", read_of("two")));
            assert_eq!(
                runs(&r),
                [json!("one }"), json!("two")],
                "{id} {over}: {r:?}"
            );
            assert!(r.bad.is_none(), "{id} {over}: {r:?}");
            let told = r.slips.clone().unwrap_or_else(|| panic!("{id}: not told"));
            let why = crate::model_format::fill(
                crate::model_format::texts::FAULT_STRAY_CLOSER,
                &[("tag", over.trim())],
            );
            assert!(told.contains(&why), "{id}: {told}");
            assert!(!r.text.contains(close), "{id}: kept: {}", r.text);
            // alone it runs too, and is told
            let r = answer(id, &bad);
            assert_eq!(runs(&r), [json!("one }")], "{id} {over}: {r:?}");
            assert!(r.bad.is_none() && r.slips.is_some(), "{id} {over}: {r:?}");
        }
        // another end in the closer's place, last in the answer or not
        for end in ["</end>", "}</end>", "}", "\n</end>"] {
            let bad = format!("{open}{}{end}", ours("one }"));
            for text in [
                bad.clone(),
                format!("First.\n{bad}\nThen.\n{}", read_of("two")),
            ] {
                let r = answer(id, &text);
                assert_eq!(runs(&r)[0], json!("one }"), "{id} {end}: {r:?}");
                assert!(r.bad.is_none(), "{id} {end}: {r:?}");
                let told = r.slips.clone().unwrap_or_else(|| panic!("{id}: not told"));
                assert!(told.contains(end.trim()), "{id}: {told}");
                assert!(
                    !r.text.contains(end) || end == "}",
                    "{id}: kept: {}",
                    r.text
                );
            }
        }
        // the end of the answer (`done`) keeps what is left of its block, so it is told
        let done = super::render_one(
            Grammar::shipped(),
            &Call {
                name: "done".into(),
                arguments: json!({}),
            },
        );
        for end in [format!("}}{close}"), "}".to_string(), close.to_string()] {
            let text = format!("Done.\n{open}{done}{end}\nmore");
            let decl = crate::model_format::of(id);
            let (kept, _) = crate::model_format::end::settle(&text, decl);
            assert!(kept.ends_with(end.trim()), "{id}: {kept}");
            let r = answer(id, kept);
            assert!(r.bad.is_none(), "{id} {end}: {r:?}");
            assert_eq!(r.slips.is_some(), end.trim() != close.trim(), "{id}: {r:?}");
        }
        // two objects in one block: neither is guessed at
        let r = answer(id, &format!("{open}{}{}{close}", ours("a"), ours("b")));
        assert!(r.bad.is_some() && runs(&r).is_empty(), "{id}: {r:?}");
    }
    assert!(held > 0, "no form holds our object as it is");
}
