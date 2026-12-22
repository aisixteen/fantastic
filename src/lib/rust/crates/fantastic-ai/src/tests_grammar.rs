//! The call grammar (#760): the shipped set loads, a bad set is refused by name, every
//! tool's call round-trips under each set and form, a call written in one set is refused by
//! the other's reader, and no tag or delimiter literal is left in the reader's code.

use serde_json::{json, Map, Value};

use super::sets::{call_in, in_set, json_of, set_b, sets, xml_of};
use super::{Grammar, GrammarError, FIELDS, SHIPPED};
use crate::call_check::check;
use crate::dialect::{render_one, Call};
use crate::model_format::texts::REPORT_JSON;
use crate::tool_parse::from_call::tool_call;
use crate::tool_parse::{calls_of, ROUTING, TOOLS};

// ─── the two sets ─────────────────────────────────────────────────────────────

#[test]
fn the_shipped_set_loads_and_writes_todays_form() {
    let g = Grammar::load(SHIPPED).expect("the shipped set loads");
    assert_eq!((g.think_open(), g.think_close()), ("<think>", "</think>"));
    let shipped: Value = serde_json::from_str(SHIPPED).expect("the shipped set is JSON");
    let tag = |k: &str| shipped["xml"][k].as_str().expect("a tag").to_string();
    assert_eq!(
        [
            g.call_open(),
            g.name_close(),
            g.call_close(),
            g.argument_open(),
            g.argument_close()
        ],
        [
            tag("call_open"),
            tag("name_close"),
            tag("call_close"),
            tag("argument_open"),
            tag("argument_close")
        ]
    );
    assert_eq!(g.tools(), TOOLS);
    assert_eq!(g.routes(), ROUTING);
    assert_eq!(
        render_one(
            &g,
            &Call {
                name: "done".into(),
                arguments: json!({})
            }
        ),
        r#"{"name":"done","arguments":{}}"#
    );
}

/// Set B writes every entry otherwise but `send` and `">`: a suite that passes under both
/// sets reads none of the others from a literal.
#[test]
fn set_b_differs_from_the_shipped_set_in_every_other_entry() {
    let (a, b) = (Grammar::shipped(), set_b());
    let entries = |g: &'static Grammar| g.markup().into_iter().chain(g.names()).collect::<Vec<_>>();
    let same: Vec<String> = entries(a)
        .into_iter()
        .zip(entries(b))
        .filter(|((_, x), (_, y))| x == y)
        .map(|((e, _), _)| e)
        .collect();
    assert_eq!(same, ["xml.name_close", "tools.send"]);
}

// ─── set validation: one refusal per case ─────────────────────────────────────

/// The shipped file with `entry` (`group.id`) set to `v`.
fn with(entry: &str, v: Value) -> String {
    let mut root: Value = serde_json::from_str(SHIPPED).expect("json");
    let (group, id) = entry.split_once('.').expect("group.id");
    root[group][id] = v;
    root.to_string()
}

fn refused(text: &str) -> GrammarError {
    Grammar::load(text).expect_err("refused")
}

#[test]
fn an_empty_tag_is_refused() {
    assert_eq!(
        refused(&with("think.open", json!(""))),
        GrammarError::Empty("think.open".into())
    );
    assert_eq!(
        refused(&with("xml.call_close", json!(""))),
        GrammarError::Empty("xml.call_close".into())
    );
    assert_eq!(
        refused(&with("tools.done", json!(""))),
        GrammarError::Empty("tools.done".into())
    );
}

#[test]
fn a_header_set_that_cannot_be_read_back_is_refused() {
    assert_eq!(
        refused(&with("headers.dot", json!("::"))),
        GrammarError::NotOneChar("headers.dot".into())
    );
    assert_eq!(
        refused(&with("headers.close", json!(""))),
        GrammarError::Empty("headers.close".into())
    );
    let mut root: Value = serde_json::from_str(SHIPPED).expect("json");
    root.as_object_mut().expect("object").remove("headers");
    assert_eq!(
        refused(&root.to_string()),
        GrammarError::Missing("headers".into())
    );
    assert_eq!(
        refused(&with("headers.other", json!("x"))),
        GrammarError::Unknown("headers.other".into())
    );
}

#[test]
fn a_duplicated_tag_is_refused() {
    assert_eq!(
        refused(&with(
            "xml.argument_close",
            json!(Grammar::shipped().call_close())
        )),
        GrammarError::Duplicate("xml.call_close".into(), "xml.argument_close".into())
    );
}

#[test]
fn a_tag_that_is_a_prefix_of_another_is_refused() {
    assert_eq!(
        refused(&with(
            "think.open",
            json!(&Grammar::shipped().call_open()[..4])
        )),
        GrammarError::Prefix("think.open".into(), "xml.call_open".into())
    );
}

#[test]
fn colliding_open_and_close_tags_are_refused() {
    assert_eq!(
        refused(&with("think.close", json!("<think>/"))),
        GrammarError::Collide("think.open".into(), "think.close".into())
    );
}

#[test]
fn a_char_that_breaks_escaping_is_refused() {
    let g = Grammar::shipped();
    let inside = |tag: &str, c: char| {
        let mut v = tag.to_string();
        v.insert(tag.len() - 1, c);
        v
    };
    for (entry, v, c) in [
        ("think.open", "<th\\ink>".to_string(), '\\'),
        ("xml.call_close", inside(g.call_close(), '`'), '`'),
        ("xml.argument_close", inside(g.argument_close(), '{'), '{'),
        // a value is searched for this tag: compact JSON writes `a` outside a string
        ("xml.call_open", format!("a{}", g.call_open()), 'a'),
        // a name runs up to this delimiter, and a name may hold `x`
        ("xml.name_close", "x>".to_string(), 'x'),
        // a name is an identifier
        ("tools.done", "all-done".to_string(), '-'),
    ] {
        assert_eq!(
            refused(&with(entry, json!(v))),
            GrammarError::Escaping(entry.into(), c),
            "{entry}"
        );
    }
}

#[test]
fn a_name_that_clashes_with_a_field_or_a_verb_is_refused() {
    for f in FIELDS {
        assert_eq!(
            refused(&with("tools.keep", json!(f))),
            GrammarError::Clash("tools.keep".into(), format!("field `{f}`"))
        );
    }
    for v in fantastic_kernel::declared::kernel_verbs() {
        assert_eq!(
            refused(&with("routing.title", json!(v.name))),
            GrammarError::Clash("routing.title".into(), format!("verb `{}`", v.name))
        );
    }
}

#[test]
fn two_names_spelled_alike_are_refused() {
    assert_eq!(
        refused(&with("tools.stop", json!("done"))),
        GrammarError::SameName("tools.done".into(), "tools.stop".into())
    );
}

#[test]
fn a_file_of_another_shape_is_refused_by_entry() {
    assert!(matches!(refused("[]"), GrammarError::Shape(_)));
    assert!(matches!(refused("{"), GrammarError::Shape(_)));
    let mut root: Value = serde_json::from_str(SHIPPED).expect("json");
    root["xml"]
        .as_object_mut()
        .expect("xml")
        .remove("call_open");
    assert_eq!(
        refused(&root.to_string()),
        GrammarError::Missing("xml.call_open".into())
    );
    assert_eq!(
        refused(&with("keys.extra", json!("x"))),
        GrammarError::Unknown("keys.extra".into())
    );
    assert_eq!(
        refused(&with("keys.name", json!(7))),
        GrammarError::NotText("keys.name".into())
    );
}

// ─── round trip ───────────────────────────────────────────────────────────────

/// A value holding every markup entry of `g`, a whole call written in `g`, and the chars
/// escaping works on.
fn tags_of(g: &Grammar) -> String {
    let done = render_one(
        g,
        &call_in(
            g,
            &Call {
                name: "done".into(),
                arguments: json!({}),
            },
        ),
    );
    format!(
        "{} a {} {}x{} {} {}k{}v{} {done} & \\ \" `",
        g.think_open(),
        g.think_close(),
        g.call_open(),
        g.name_close(),
        g.call_close(),
        g.argument_open(),
        g.name_close(),
        g.argument_close(),
    )
}

/// One call of every tool, written in the shipped set, its text values holding `tags`.
fn every_shape(tags: &str) -> Vec<Call> {
    let routing = json!({
        "target_id": "files", "to": ["files", "notes"], "re": tags, "reply_to": "r1",
        "title": tags, "timeout": 30, "retries": 2, "id": tags,
    });
    assert_eq!(
        routing.as_object().map(Map::len),
        Some(ROUTING.len()),
        "every routing name"
    );
    TOOLS
        .iter()
        .map(|t| {
            let arguments = match *t {
                "send" => json!({"routing": routing, "payload": {"type": "write", "text": tags, "n": 1.5, "on": true, "none": null, "list": [tags]}}),
                "done" => json!({}),
                "inquiry_answer" => json!({"answer": tags}),
                "keep" => json!({"of": [1, 2], "summary": tags}),
                "line_summary" => json!({"text": tags}),
                "stop" => json!({"reason": tags}),
                other => panic!("a tool with no shape here: {other}"),
            };
            Call { name: (*t).into(), arguments }
        })
        .collect()
}

/// Every tool's call is assembled, rendered, parsed back and checked under each set and
/// form, its values holding the set's own tags: the call read back is the call written,
/// the router reads it as under the shipped set, and the checker reports nothing.
#[test]
fn every_shape_round_trips_under_each_set_and_form() {
    for g in sets() {
        let tags = tags_of(g);
        for shipped in every_shape(&tags) {
            let call = call_in(g, &shipped);
            let routed = tool_call(g, &call).unwrap_or_else(|e| panic!("{}: {e}", call.name));
            let want = tool_call(Grammar::shipped(), &shipped).expect("the shipped call reads");
            assert_eq!(
                (routed.name.as_str(), &routed.arguments),
                (want.name.as_str(), &want.arguments),
                "the router reads the same call"
            );
            for d in [json_of(g), xml_of(g)] {
                let text = crate::dialect::written::calls_in(d, std::slice::from_ref(&call))
                    .unwrap_or_else(|e| panic!("{}: {e}", d.id));
                let (prose, back) = crate::dialect::written::read_in(d, &text)
                    .unwrap_or_else(|e| panic!("{} {}: {e}\n{text}", d.id, call.name));
                assert_eq!(
                    back,
                    crate::dialect::written::calls_said(d.id, std::slice::from_ref(&call)),
                    "{}: {text}",
                    d.id
                );
                assert!(prose.trim().is_empty(), "{}: {prose:?}", d.id);
                let reports = check(&text, 1, d);
                assert!(reports.is_empty(), "{}: {text}\n{reports:?}", d.id);
            }
            let text = render_one(g, &call);
            let read = calls_of(g, &text);
            assert_eq!(read.len(), 1, "{text}");
            assert_eq!(
                (read[0].name.as_str(), &read[0].arguments),
                (want.name.as_str(), &want.arguments)
            );
        }
    }
}

// ─── mixing sets ──────────────────────────────────────────────────────────────

/// A call written in one set, read by the other: no call is read, and the checker refuses
/// the call by name and writes it in the reader's form. Never a partial read.
#[test]
fn a_call_written_in_one_set_is_refused_by_the_other() {
    let send = Call {
        name: "send".into(),
        arguments: json!({"routing": {"target_id": "files"}, "payload": {"type": "reflect"}}),
    };
    for (from, to) in [(sets()[0], sets()[1]), (sets()[1], sets()[0])] {
        let text = render_one(from, &call_in(from, &send));
        assert!(calls_of(to, &text).is_empty(), "{text}");
        let (_, read) = crate::dialect::written::read_in(json_of(to), &text).expect("parses");
        assert!(read.is_empty(), "{text}: {read:?}");
        let reports = check(&text, 0, json_of(to));
        assert_eq!(reports.len(), 1, "{text}: {reports:?}");
        assert!(reports[0].contains(REPORT_JSON), "{}", reports[0]);
        let own = format!(
            "write it as:\n{{\"{}\":\"send\",\"{}\":",
            to.key("name"),
            to.key("arguments")
        );
        assert!(reports[0].contains(&own), "{}\nwant: {own}", reports[0]);
    }
}

/// The XML twin of one set, read by the other's: no call is read from it, whole or in part.
#[test]
fn an_xml_call_written_in_one_set_reads_no_call_in_the_other() {
    let done = Call {
        name: "done".into(),
        arguments: json!({}),
    };
    for (from, to) in [(sets()[0], sets()[1]), (sets()[1], sets()[0])] {
        let text = crate::dialect::written::calls_in(xml_of(from), &[call_in(from, &done)])
            .expect("renders");
        let (_, read) = crate::dialect::written::read_in(xml_of(to), &text).expect("parses");
        assert!(read.is_empty(), "{text}: {read:?}");
        assert!(calls_of(to, &text).is_empty(), "{text}");
    }
}

/// The translation the two-set suites read set B through writes a text of the shipped
/// set in set B: markup, an XML opener's name, and names in quotes, plain or escaped.
#[test]
fn a_shipped_text_reads_in_set_b() {
    let b = set_b();
    assert_eq!(
        in_set(
            b,
            r#"<think>x</think> {"name":"send","arguments":{"routing":{"target_id":"a"},"payload":{"type":"t","id":"\"done\""}}}"#
        ),
        r#"<ponder>x</ponder> {"tool_name":"send","args":{"route":{"dest":"a"},"body":{"type":"t","ref":"\"finish\""}}}"#
    );
    let s = Grammar::shipped();
    let block = |g: &Grammar, tool: &str, arg: &str| {
        format!(
            "{}{tool}{}\n{}{arg}{}{{}}{}\n{}",
            g.call_open(),
            g.name_close(),
            g.argument_open(),
            g.name_close(),
            g.argument_close(),
            g.call_close()
        )
    };
    assert_eq!(
        in_set(b, &block(s, "done", "routing")),
        block(b, "finish", "route")
    );
    // set B's own tags, written out: the expected side does not read them back from the accessors
    assert_eq!(
        block(b, "finish", "route"),
        "<call tool=\"finish\">\n<arg key=\"route\">{}</arg>\n</call>"
    );
    let shipped = "<think>{\"name\":\"done\"}</think>";
    assert_eq!(in_set(Grammar::shipped(), shipped), shipped);
}

// ─── no literals ──────────────────────────────────────────────────────────────

/// The reader's code: the files #760 lists, at today's paths, and the ones that took their
/// literals over.
const READER: [&str; 17] = [
    "tool_parse/mod.rs",
    "tool_parse/markup.rs",
    "tool_parse/from_call.rs",
    "tool_parse/render.rs",
    "tool_parse/shape.rs",
    "tool_parse/typed.rs",
    "dialect/mod.rs",
    "call_check.rs",
    "think.rs",
    "assembly.rs",
    "route.rs",
    "projection.rs",
    "history_view.rs",
    "stream_parts.rs",
    "strategies/mod.rs",
    "model_format/read.rs",
    "model_format/pass.rs",
];

/// `src` up to its first inline test module, without comment lines: the code that runs.
fn code_of(src: &str) -> String {
    let inline_tests = regex::Regex::new(r"#\[cfg\(test\)\]\s*mod \w+ \{").expect("regex");
    let end = inline_tests.find(src).map_or(src.len(), |m| m.start());
    src[..end]
        .lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The tag literals of the shipped set, plain and as Rust string escapes.
fn shipped_tags() -> Vec<String> {
    let g = Grammar::shipped();
    let mut tags: Vec<String> = g
        .markup()
        .into_iter()
        .map(|(_, t)| t.to_string())
        .filter(|t| t != g.name_close())
        .collect();
    let escaped: Vec<String> = tags
        .iter()
        .filter(|t| t.contains('"'))
        .map(|t| t.replace('"', "\\\""))
        .collect();
    tags.extend(escaped);
    tags
}

/// Each `file: `tag` in: line` of `src`'s code that holds one of `tags`.
fn literals_in(file: &str, src: &str, tags: &[String]) -> Vec<String> {
    let mut found = Vec::new();
    for line in code_of(src).lines() {
        found.extend(
            tags.iter()
                .filter(|t| line.contains(t.as_str()))
                .map(|t| format!("{file}: `{t}` in: {}", line.trim())),
        );
    }
    found
}

/// The fewest tag literals the set holds and the fewest code lines the scan reads (the set holds
/// more than this and the reader's files thousands of lines, 2026-12-14): a scan with no tag, or
/// over files that read as empty, passes every file (#928).
const MIN_TAGS: usize = 6;
const MIN_CODE_LINES: usize = 3000;

/// Why `tags` tag literals and `lines` code lines are too few for the reader scan, or `None`.
fn scan_floor(tags: usize, lines: usize) -> Option<String> {
    let mut why = Vec::new();
    if tags < MIN_TAGS {
        why.push(format!("{tags} tag literals, fewer than {MIN_TAGS}"));
    }
    if lines < MIN_CODE_LINES {
        why.push(format!("{lines} code lines, fewer than {MIN_CODE_LINES}"));
    }
    (!why.is_empty()).then(|| {
        format!(
            "{}: a scan that reads nothing proves nothing",
            why.join(", ")
        )
    })
}

/// THE EMPTY-SCAN CONTROL of the reader scan's floors (#928): no tags and no code each fail by name.
#[test]
fn an_empty_reader_scan_fails_the_floors() {
    assert_eq!(scan_floor(0, 0).as_deref(), Some("0 tag literals, fewer than 6, 0 code lines, fewer than 3000: a scan that reads nothing proves nothing"));
    assert!(scan_floor(0, MIN_CODE_LINES).is_some_and(|m| m.starts_with("0 tag literals")));
    assert!(scan_floor(MIN_TAGS, 0).is_some_and(|m| m.starts_with("0 code lines")));
    assert_eq!(scan_floor(MIN_TAGS, MIN_CODE_LINES), None);
    assert_eq!(
        code_of("").lines().count(),
        0,
        "an empty source reads as no code line"
    );
}

/// No tag or delimiter of the shipped set is written in the reader's code, plain or as a
/// Rust string literal escapes it: every one comes from the loaded set. `">` is left out:
/// it ends any HTML attribute.
#[test]
fn no_tag_or_delimiter_literal_is_left_in_the_readers_code() {
    let tags = shipped_tags();
    assert_eq!(scan_floor(tags.len(), MIN_CODE_LINES), None);
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut found: Vec<String> = Vec::new();
    let mut lines = 0;
    for file in READER {
        let src = std::fs::read_to_string(dir.join(file)).unwrap_or_else(|e| panic!("{file}: {e}"));
        lines += code_of(&src).lines().count();
        found.extend(literals_in(file, &src, &tags));
    }
    assert_eq!(scan_floor(MIN_TAGS, lines), None);
    assert!(
        found.is_empty(),
        "tag literals in the reader's code:\n{}",
        found.join("\n")
    );
}

/// NO PIECE OF A CALL in a text a model reads (#1313): a text shows a whole call, which the
/// chat's dialect writes, or says it in words. How JSON holds a value is said to those who
/// write JSON alone. The texts of every other crate are read too (#1322): what an agent answers
/// is read by a chat of any dialect. Not a schema's own words, which name the fields a reply
/// has, nor the scenario agents', which are such words.
#[test]
fn no_text_holds_a_piece_of_a_call() {
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = vec![src.join("res/refusals.txt")];
    for dir in ["model_format/res/texts", "model_format/res/shared"] {
        files.extend(
            std::fs::read_dir(src.join(dir))
                .expect("a folder")
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|e| e == "txt")),
        );
    }
    assert!(files.len() > 60, "{} texts", files.len());
    let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let ours = files.len();
    for dir in [crates.clone(), crates.join("bundles")] {
        for e in std::fs::read_dir(dir).expect("a folder").flatten() {
            if ["fantastic-ai", "fantastic-scenario-probes"]
                .contains(&&*e.file_name().to_string_lossy())
            {
                continue;
            }
            for res in ["src/res", "src/refusal/res"] {
                let texts = std::fs::read_dir(e.path().join(res))
                    .into_iter()
                    .flatten()
                    .flatten();
                files.extend(texts.map(|t| t.path()).filter(|p| {
                    p.extension().is_some_and(|e| e == "txt")
                        && !p.ends_with("schema.txt")
                        && !p.ends_with("man.txt")
                }));
            }
        }
    }
    assert!(
        files.len() > ours + 15,
        "{} texts of other crates",
        files.len() - ours
    );
    let place = regex::Regex::new(r"\{[a-z_]+\}").expect("a place to fill");
    let piece = regex::Regex::new(r#""[a-z_]+"\s*:|\{[a-z_]+\??(, [a-z_]+\??)+\}|\{[a-z_]+: "#)
        .expect("a piece");
    let mut found = Vec::new();
    for f in files {
        let text = std::fs::read_to_string(&f).expect("a text");
        // a name in braces is filled; a call holds it as a number would stand
        let text = place.replace_all(&text, "1");
        for seg in crate::dialect::split(Grammar::shipped(), &text) {
            let crate::dialect::Seg::Text(t) = seg else {
                continue;
            };
            // a line that is JSON whole is a value, no piece
            let whole = |l: &&str| serde_json::from_str::<Value>(l).is_ok();
            for line in t.lines().filter(|l| piece.is_match(l) && !whole(l)) {
                found.push(format!("{}: {line}", f.display()));
            }
        }
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
}

/// OUTSIDE THE DIALECT LAYER (#1313) no source of the crate writes the markup of any dialect,
/// or asks which one is active: it works on parts.
#[test]
fn only_the_dialect_layer_knows_a_dialect() {
    let mut marks: Vec<String> = crate::dialect::markup_of(Grammar::shipped())
        .into_iter()
        .flat_map(|(a, b)| [a, b])
        .filter(|t| t.len() > 3)
        .map(str::to_string)
        .collect();
    marks.extend(shipped_tags().into_iter().filter(|t| !t.contains("think")));
    marks.extend([".dialect.id ==", ".dialect.id !=", ".dialect.holds"].map(String::from));
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let (mut dirs, mut found, mut lines) = (vec![src.clone()], Vec::new(), 0);
    while let Some(dir) = dirs.pop() {
        for e in std::fs::read_dir(&dir).expect("a folder").flatten() {
            let (path, name) = (e.path(), e.file_name().to_string_lossy().to_string());
            if path.is_dir() {
                if name != "dialect" && name != "res" {
                    dirs.push(path);
                }
            } else if name.ends_with(".rs") && !name.starts_with("tests") {
                let text = std::fs::read_to_string(&path).expect("a source");
                lines += code_of(&text).lines().count();
                found.extend(literals_in(&name, &text, &marks));
            }
        }
    }
    assert!(lines > 10_000, "{lines} lines read");
    assert!(found.is_empty(), "{}", found.join("\n"));
}

/// THE NEGATIVE CONTROL of the scan (#928): a planted reader source that writes a shipped tag
/// is found by file and tag, in code; the same tag in a comment, and in an inline test module, is not.
#[test]
fn the_source_check_finds_a_planted_literal() {
    let tags = shipped_tags();
    let tag = tags[0].clone();
    let planted = format!("fn f() -> &'static str {{\n    \"{tag}\"\n}}\n// \"{tag}\" in a comment\n#[cfg(test)]\nmod tests {{\n    const T: &str = \"{tag}\";\n}}\n");
    let got = literals_in("planted.rs", &planted, &tags);
    assert!(
        !got.is_empty()
            && got
                .iter()
                .all(|l| l.starts_with("planted.rs: ") && l.ends_with(&format!("in: \"{tag}\""))),
        "{got:?}"
    );
    assert!(got.iter().any(|l| l.contains(&format!("`{tag}`"))));
    assert!(literals_in("clean.rs", "fn f() {}\n", &tags).is_empty());
    let closer = Grammar::shipped().call_close();
    let code = code_of(&format!("fn f() -> &'static str {{\n    \"{closer}\"\n}}\n// \"<think>\" in a comment\n#[cfg(test)]\nmod tests {{\n    const T: &str = \"<think>\";\n}}\n"));
    assert!(code.contains(closer) && !code.contains("<think>"));
}

// ─── record-aware: the set a chat reads in (#709 item 2) ──────────────────────

#[test]
fn a_record_without_line_summary_reads_in_the_set_without_it() {
    let (on, off) = (Grammar::offering(true), Grammar::offering(false));
    assert!(
        std::ptr::eq(on, Grammar::shipped()),
        "on: the whole shipped set"
    );
    assert_eq!(on.tools(), TOOLS);
    assert_eq!(
        off.tools(),
        ["send", "done", "inquiry_answer", "keep", "stop"]
    );
    assert!(on.offers("line_summary") && !off.offers("line_summary"));
    assert_eq!(on.tool_id("line_summary"), Some("line_summary"));
    assert_eq!(
        off.tool_id("line_summary"),
        None,
        "off: the name is no tool"
    );
    // still spelled: a stored call renders and the name stays taken
    assert_eq!(off.tool("line_summary"), "line_summary");
    assert_eq!(off.tool_id("done"), Some("done"));
}

#[test]
fn off_the_not_a_tool_refusal_names_only_the_offered_tools() {
    let call = Call {
        name: "line_summary".into(),
        arguments: json!({"text": "reading"}),
    };
    let on = tool_call(Grammar::offering(true), &call).expect("on: a tool");
    assert_eq!(on.name, "line_summary");
    let off = tool_call(Grammar::offering(false), &call).expect_err("off: no tool");
    assert!(off.contains("`line_summary` is not a tool"), "{off}");
    assert!(
        off.contains("the tools are send, done, inquiry_answer, keep, stop;"),
        "{off}"
    );
}

#[test]
fn off_the_checker_does_not_take_a_foreign_line_summary_object_for_a_call() {
    let answer = r#"Here: {"tool": "line_summary", "parameters": {"text": "x"}}"#;
    let d_on = crate::dialect::offering(crate::dialect::DEFAULT_ID, true);
    let d_off = crate::dialect::offering(crate::dialect::DEFAULT_ID, false);
    assert_eq!(
        check(answer, 0, d_on).len(),
        1,
        "on: a call in another shape"
    );
    assert!(
        check(answer, 0, d_off).is_empty(),
        "off: no tool is named, so it is prose"
    );
}

#[test]
#[should_panic(expected = "is not a tool id")]
fn without_an_unknown_id_panics() {
    let _ = Grammar::shipped().without("write");
}
