//! The crate-read types (#854): the model id picks the `tool-parser` crate's parser, the
//! parser reads the model's native calls from raw text into the internal grammar, and a
//! model the crate has no parser for stays `default`.

use serde_json::{json, Map, Value};

use super::internal::REPORT_ROUTING;
use super::native::{make_call, REPORT_ARGS_SHAPE, REPORT_NOT_A_TOOL, REPORT_STOP_REASON};
use super::rules::{shipped, type_of};
use super::tests_rules::real_ids;
use super::{declared, fill, of, Out, DEFAULT, REGISTRY};
use crate::tool_parse::render_call;

/// What a whole answer came to, however it was cut.
#[derive(Debug, Default, PartialEq)]
struct Seen {
    /// The prose and reasoning, in order.
    text: String,
    /// The calls, as internal text, in order.
    calls: Vec<String>,
    /// The first report, when the attempt failed.
    bad: Option<String>,
    /// The stream ended inside a call: the name when it was whole.
    open: Option<Option<String>>,
}

/// Every type read by a crate parser: the registry's, but `default`.
fn families() -> Vec<&'static str> {
    REGISTRY
        .iter()
        .map(|e| e.name)
        .filter(|n| *n != DEFAULT)
        .collect()
}

fn read(kind: &str, chunks: &[&str]) -> Seen {
    let mut out = of(kind).reader.outbound();
    let mut seen = Seen::default();
    let mut take = |outs: Vec<Out>| {
        for o in outs {
            match o {
                Out::Text(t) => seen.text.push_str(&t),
                Out::Call { text } => seen.calls.push(text),
                Out::Bad { report } => {
                    seen.bad.get_or_insert(report);
                }
                Out::Open { name, .. } => seen.open = Some(name),
            }
        }
    };
    for c in chunks {
        take(out.feed(c));
    }
    take(out.finish());
    seen
}

/// `text` whole, a char at a time, and cut in two at every char boundary.
fn cuts(text: &str) -> Vec<Vec<&str>> {
    let mut all = vec![vec![text]];
    all.push(
        text.char_indices()
            .map(|(i, c)| &text[i..i + c.len_utf8()])
            .collect(),
    );
    for (i, _) in text.char_indices().skip(1) {
        all.push(vec![&text[..i], &text[i..]]);
    }
    all
}

/// The answer read the same however it is cut; that one reading.
fn steady(kind: &str, text: &str) -> Seen {
    let whole = read(kind, &[text]);
    for chunks in cuts(text) {
        assert_eq!(read(kind, &chunks), whole, "{kind}: cut {chunks:?}");
    }
    whole
}

fn call(name: &str, args: Value) -> String {
    let m: Map<String, Value> = args.as_object().expect("an object").clone();
    render_call(name, &m)
}

const KIMI_K3_OPEN: &str = "<|open|>";
const KIMI_K3_SEP: &str = "<|sep|>";
const KIMI_K3_CLOSE: &str = "<|close|>";
const NS: &str = "]<]minimax[>[";

/// One `done` call with `result` = `ok`, in each family's own form, after some prose.
fn samples() -> Vec<(&'static str, String)> {
    let kimi_k3 = format!(
        "{o}response{s}Prose.{c}response{s}{o}tools{s}{o}call tool=\"done\" index=\"1\"{s}{o}argument key=\"result\" type=\"string\"{s}ok{c}argument{s}{c}call{s}{c}tools{s}",
        o = KIMI_K3_OPEN,
        s = KIMI_K3_SEP,
        c = KIMI_K3_CLOSE
    );
    let m3 = format!(
        "{NS}<tool_call>\n{NS}<invoke name=\"done\">{NS}<result>ok{NS}</result>{NS}</invoke>\n{NS}</tool_call>"
    );
    vec![
        (
            "qwen",
            "Prose. <tool_call>\n{\"name\": \"done\", \"arguments\": {\"result\": \"ok\"}}\n</tool_call>".to_string(),
        ),
        (
            "inkling",
            "<|message_model|><|content_text|>Prose.<|end_message|><|message_model|>done<|content_invoke_tool_json|>{\"name\":\"done\",\"args\":{\"result\":\"ok\"}}<|end_message|><|content_model_end_sampling|>".to_string(),
        ),
        (
            "gemma4",
            "Prose. <|tool_call>call:done{result:<|\"|>ok<|\"|>}<tool_call|>".to_string(),
        ),
        (
            "qwen_xml",
            "Prose. <tool_call><function=done><parameter=result>ok</parameter></function></tool_call>".to_string(),
        ),
        (
            "mistral",
            "Prose.\n[TOOL_CALLS] [{\"name\": \"done\", \"arguments\": {\"result\": \"ok\"}}]".to_string(),
        ),
        (
            "llama",
            "Prose. <|python_tag|>{\"name\": \"done\", \"parameters\": {\"result\": \"ok\"}}".to_string(),
        ),
        ("pythonic", "[done(result=\"ok\")]".to_string()),
        (
            "deepseek",
            "Prose.\n<｜tool▁calls▁begin｜><｜tool▁call▁begin｜>function<｜tool▁sep｜>done\n```json\n{\"result\": \"ok\"}\n```<｜tool▁call▁end｜><｜tool▁calls▁end｜>".to_string(),
        ),
        (
            "deepseek31",
            "Prose.<｜tool▁calls▁begin｜><｜tool▁call▁begin｜>done<｜tool▁sep｜>{\"result\": \"ok\"}<｜tool▁call▁end｜><｜tool▁calls▁end｜>".to_string(),
        ),
        (
            "deepseek32",
            "Prose.\n\n<｜DSML｜function_calls>\n<｜DSML｜invoke name=\"done\">\n<｜DSML｜parameter name=\"result\" string=\"true\">ok</｜DSML｜parameter>\n</｜DSML｜invoke>\n</｜DSML｜function_calls>".to_string(),
        ),
        (
            "deepseek_v4",
            "Prose.\n\n<｜DSML｜tool_calls>\n<｜DSML｜invoke name=\"done\">\n<｜DSML｜parameter name=\"result\" string=\"true\">ok</｜DSML｜parameter>\n</｜DSML｜invoke>\n</｜DSML｜tool_calls>".to_string(),
        ),
        (
            "deepseek_v41",
            "Prose.\n\n<｜DSML｜ calls>\n<｜DSML｜ invoke name=\"done\">\n<｜DSML｜ parameter name=\"result\" string=\"true\">ok</｜DSML｜ parameter>\n</｜DSML｜ invoke>\n</｜DSML｜ calls>".to_string(),
        ),
        (
            "glm45_moe",
            "Prose.\n<tool_call>done\n<arg_key>result</arg_key>\n<arg_value>ok</arg_value>\n</tool_call>".to_string(),
        ),
        (
            "glm47_moe",
            "Prose.\n<tool_call>done<arg_key>result</arg_key><arg_value>ok</arg_value></tool_call>".to_string(),
        ),
        (
            "step3",
            "Prose.\n<｜tool_calls_begin｜>\n<｜tool_call_begin｜>function<｜tool_sep｜><steptml:invoke name=\"done\">\n<steptml:parameter name=\"result\">ok</steptml:parameter>\n</steptml:invoke><｜tool_call_end｜>\n<｜tool_calls_end｜>".to_string(),
        ),
        (
            "sarashina",
            "Prose.<|tool_calls|>[{'name': 'done', 'arguments': {'result': 'ok'}}]".to_string(),
        ),
        (
            "kimik2",
            "Prose.\n<|tool_calls_section_begin|>\n<|tool_call_begin|>functions.done:0<|tool_call_argument_begin|>{\"result\": \"ok\"}<|tool_call_end|>\n<|tool_calls_section_end|>".to_string(),
        ),
        ("kimi_k3", kimi_k3),
        (
            "minimax_m2",
            "Prose.\n<minimax:tool_call>\n<invoke name=\"done\">\n<parameter name=\"result\">ok</parameter>\n</invoke>\n</minimax:tool_call>".to_string(),
        ),
        ("minimax_m3", format!("Prose. {m3}")),
        (
            "hy_v4",
            "Prose.<tool_calls><tool_call>done<arg_key>result</arg_key><arg_value>ok</arg_value></tool_call></tool_calls>".to_string(),
        ),
        (
            "cohere",
            "<|START_RESPONSE|>Prose.<|END_RESPONSE|>\n<|START_ACTION|>\n{\"tool_name\": \"done\", \"parameters\": {\"result\": \"ok\"}}\n<|END_ACTION|>".to_string(),
        ),
    ]
}

/// The mapping: the crate picks the type by the model id, an id it has no parser for is
/// `default`.
#[test]
fn model_id_picks_the_type() {
    let rules = shipped();
    for (id, want) in [
        ("thinkingmachines/Inkling-Chat", "inkling"),
        ("google/gemma-4-27b-it", "gemma4"),
        ("Qwen/Qwen3.5-35B-A3B", "qwen_xml"),
        ("Qwen/Qwen3-Coder-30B-A3B-Instruct", "qwen_xml"),
        ("Qwen/Qwen3-8B", "qwen"),
        ("mistralai/Mistral-7B-Instruct-v0.3", "mistral"),
        ("meta-llama/Llama-3.2-3B-Instruct", "llama"),
        ("meta-llama/Llama-4-Scout-17B-16E-Instruct", "pythonic"),
        ("deepseek-ai/DeepSeek-V4.1", "deepseek_v41"),
        ("deepseek-ai/DeepSeek-V3.2-Exp", "deepseek32"),
        ("deepseek-ai/DeepSeek-V3.1", "deepseek31"),
        ("deepseek-ai/DeepSeek-V3-0324", "deepseek"),
        // the crate's catch-all for the family
        ("deepseek-ai/DeepSeek-R1", "pythonic"),
        ("zai-org/GLM-4.7-Flash", "glm47_moe"),
        ("moonshotai/Kimi-K2-Instruct", "kimik2"),
        ("MiniMaxAI/MiniMax-M3", "minimax_m3"),
        ("MiniMaxAI/MiniMax-M2", "minimax_m2"),
        ("CohereForAI/c4ai-command-r-plus", "cohere"),
        // no parser in the crate for these: the tag grammar
        ("meta-llama/Llama-3.1-8B-Instruct", DEFAULT),
        ("google/gemma-3-27b-it", DEFAULT),
        ("openai/gpt-oss-20b", DEFAULT),
        ("microsoft/phi-4", DEFAULT),
        ("deepseek-ai/DeepSeek-R1-Distill-Qwen-7B", DEFAULT),
        ("Qwen/Qwen3-Embedding-8B", DEFAULT),
        ("stub", DEFAULT),
        ("", DEFAULT),
    ] {
        assert_eq!(type_of(rules, id), want, "{id}");
    }
    for r in &rules.rules {
        assert!(declared(r.kind).is_some(), "{}", r.kind);
    }
    for f in families() {
        assert!(declared(f).is_some(), "{f} has no type");
    }
}

/// The type of every real id is the one the crate's own mapping gives it (`default` where
/// the crate maps it to no parser of its own, or the id is one of our exclusions), and every
/// type is a parser the crate has. No id of the table is skipped.
#[test]
fn types_are_the_crates_mapping() {
    let factory = tool_parser::ParserFactory::new();
    for f in families() {
        assert!(factory.has_parser(f), "the crate has no parser `{f}`");
    }
    let rules = shipped();
    for (id, kind) in real_ids() {
        let lower = id.to_lowercase();
        let excluded = rules.rules.iter().any(|r| lower.contains(r.contains.as_str()));
        let want = match factory.registry().resolve_model_to_parser(&id) {
            Some(parser) if !excluded && families().contains(&parser.as_str()) => parser,
            _ => DEFAULT.to_string(),
        };
        assert_eq!(kind, want, "{id}: the table");
        assert_eq!(type_of(rules, &id), want, "{id}: the type");
    }
}

/// Each family's call is read to the same internal call, with the prose before it, however
/// the stream is cut: whole, a char at a time, and in two at every boundary.
#[test]
fn every_family_reads_its_call_at_every_cut() {
    let want = call("done", json!({"result": "ok"}));
    let all = samples();
    let mut names: Vec<&str> = all.iter().map(|(k, _)| *k).collect();
    names.sort_unstable();
    let mut fams = families();
    fams.sort_unstable();
    assert_eq!(names, fams, "a sample per family");
    for (kind, text) in &all {
        let seen = steady(kind, text);
        assert_eq!(seen.calls, vec![want.clone()], "{kind}: {seen:?}");
        assert_eq!(seen.bad, None, "{kind}");
        assert_eq!(seen.open, None, "{kind}");
        assert!(seen.text.contains("Prose") || *kind == "pythonic", "{kind}: {seen:?}");
        assert!(!seen.text.contains("done"), "{kind}: the call leaked: {seen:?}");
    }
}

/// Several calls in one answer come out in order, one internal call each.
#[test]
fn several_calls_in_order() {
    let a = call("done", json!({"result": "a"}));
    let b = call("done", json!({"result": "b"}));
    let k2 = |n: u8, v: &str| {
        format!("<|tool_call_begin|>functions.done:{n}<|tool_call_argument_begin|>{{\"result\": \"{v}\"}}<|tool_call_end|>")
    };
    for (kind, text) in [
        (
            "kimik2",
            format!(
                "<|tool_calls_section_begin|>{}{}<|tool_calls_section_end|>",
                k2(0, "a"),
                k2(1, "b")
            ),
        ),
        (
            "qwen_xml",
            "<tool_call><function=done><parameter=result>a</parameter></function></tool_call><tool_call><function=done><parameter=result>b</parameter></function></tool_call>".to_string(),
        ),
        (
            "mistral",
            "[TOOL_CALLS] [{\"name\": \"done\", \"arguments\": {\"result\": \"a\"}}, {\"name\": \"done\", \"arguments\": {\"result\": \"b\"}}]".to_string(),
        ),
        (
            "llama",
            "<|python_tag|>{\"name\": \"done\", \"parameters\": {\"result\": \"a\"}};{\"name\": \"done\", \"parameters\": {\"result\": \"b\"}}".to_string(),
        ),
        ("pythonic", "[done(result=\"a\"), done(result=\"b\")]".to_string()),
    ] {
        let seen = steady(kind, &text);
        assert_eq!(seen.calls, vec![a.clone(), b.clone()], "{kind}: {seen:?}");
        assert_eq!(seen.bad, None, "{kind}");
    }
}

/// A `send` is read into the internal routing and payload, a `stop` needs its reason, and
/// a name that is not ours or arguments of the wrong shape are a `Bad` with a report.
#[test]
fn calls_the_internal_grammar_refuses() {
    let k2 = |name: &str, args: &str| {
        format!(
            "<|tool_calls_section_begin|><|tool_call_begin|>functions.{name}:0<|tool_call_argument_begin|>{args}<|tool_call_end|><|tool_calls_section_end|>"
        )
    };
    let send = steady(
        "kimik2",
        &k2(
            "send",
            r#"{"routing": {"target_id": "core"}, "payload": {"type": "reflect"}}"#,
        ),
    );
    assert_eq!(send.bad, None, "{send:?}");
    assert_eq!(
        send.calls,
        vec![call(
            "send",
            json!({"target_id": "core", "payload": {"type": "reflect"}})
        )]
    );
    let no_routing = steady("kimik2", &k2("send", r#"{"payload": {"type": "reflect"}}"#));
    assert_eq!(no_routing.bad.as_deref(), Some(REPORT_ROUTING));
    assert!(no_routing.calls.is_empty());
    let stop = steady("kimik2", &k2("stop", "{}"));
    assert_eq!(stop.bad.as_deref(), Some(REPORT_STOP_REASON));
    let stop_ok = steady("kimik2", &k2("stop", r#"{"reason": "no way"}"#));
    assert_eq!(stop_ok.calls, vec![call("stop", json!({"reason": "no way"}))]);
    // a name that is not ours: the crate's parsers that know the names drop the call, so
    // nothing runs; one that passes it on gets the report
    let name = steady("kimik2", &k2("bogus", r#"{"a": "b"}"#));
    assert!(name.calls.is_empty(), "{name:?}");
    assert_eq!(
        make_call("bogus", r#"{"a": "b"}"#),
        Err(fill(
            REPORT_NOT_A_TOOL,
            &[
                ("name", "bogus"),
                ("tools", &crate::tool_parse::TOOLS.join(", "))
            ]
        ))
    );
    assert_eq!(
        make_call("done", r#"{"result": "o"#),
        Err(String::new()),
        "a cut one is not a refusal"
    );
    assert_eq!(
        make_call("done", "[1, 2]"),
        Err(REPORT_ARGS_SHAPE.to_string())
    );
    let shape = steady("kimik2", &k2("done", r#"[1, 2]"#));
    assert!(shape.calls.is_empty(), "{shape:?}");
}

/// A stream that ends inside a call is `Open` after the name, and no call runs.
#[test]
fn a_cut_call_is_open() {
    let seen = steady(
        "kimik2",
        "Prose.<|tool_calls_section_begin|><|tool_call_begin|>functions.done:0<|tool_call_argument_begin|>{\"result\": \"o",
    );
    assert!(seen.calls.is_empty(), "{seen:?}");
    assert_eq!(seen.bad, None);
    assert_eq!(seen.open, Some(Some("done".to_string())), "{seen:?}");
    assert!(seen.text.contains("Prose."));
}

/// A call inside the model's reasoning is not a call.
#[test]
fn reasoning_holds_no_calls() {
    let text = "<think>[TOOL_CALLS] [{\"name\": \"done\", \"arguments\": {\"result\": \"no\"}}]</think>Then: [TOOL_CALLS] [{\"name\": \"done\", \"arguments\": {\"result\": \"ok\"}}]";
    let seen = steady("mistral", text);
    assert_eq!(seen.calls, vec![call("done", json!({"result": "ok"}))]);
    assert!(seen.text.starts_with("<think>[TOOL_CALLS]"), "{seen:?}");
    assert!(seen.text.contains("</think>Then:"), "{seen:?}");
}

/// The fallback is the tag grammar, kept: what has no native marker in it is read by the
/// `default` reader, whichever crate type the model is.
#[test]
fn the_tag_grammar_is_read_as_before() {
    let xml = "I will write.\n<call name=\"done\">\n<result>ok</result>\n</call>";
    let foreign = "<call name=\"send\"><target_id>x</target_id></call>";
    let open = "<call name=\"done\">\n<result>o";
    let json_form = "{\"name\": \"done\", \"arguments\": {}}";
    let words = "Just prose, no call at all.";
    for text in [xml, foreign, open, json_form, words, ""] {
        let base = steady(DEFAULT, text);
        for kind in families() {
            if ["llama", "pythonic", "sarashina"].contains(&kind) {
                // a bare JSON object or `[...]` list is their call form
                continue;
            }
            assert_eq!(steady(kind, text), base, "{kind}: {text:?}");
        }
    }
    // and a default pass keeps routing the tag text it forwards
    let seen = steady(DEFAULT, xml);
    assert_eq!(seen.text, xml);
    assert!(seen.calls.is_empty());
}

/// The same types, one answer at a time: a reader made for one answer holds nothing of the
/// last.
#[test]
fn a_reader_is_one_answer() {
    let (kind, text) = &samples()[3];
    let a = read(kind, &[text]);
    let b = read(kind, &[text]);
    assert_eq!(a, b);
    let mut out = of(kind).reader.outbound();
    let _ = out.feed(text);
    let _ = out.finish();
    let mut fresh = of(kind).reader.outbound();
    let mut got = fresh.feed("hello");
    got.extend(fresh.finish());
    assert_eq!(read(kind, &["hello"]).text, "hello");
    assert!(got.iter().all(|o| matches!(o, Out::Text(_))));
}

/// A tag-grammar call keeps its bytes whatever the type: a body holding the native
/// markers, reasoning tags and odd whitespace is value bytes and comes out as written.
#[test]
fn the_tag_grammar_keeps_bytes() {
    let body = "line 1\r\n\t<tool_call>[TOOL_CALLS]<think>\n<|tool_call_begin|>  \n</call></think>  ";
    let text = format!(
        "Writing.\n<call name=\"send\">\n<routing><target_id>notes</target_id>\n</routing>\n<payload><type>write</type>\n<bytes>{body}</bytes>\n</payload>\n</call>\nDone."
    );
    let base = steady(DEFAULT, &text);
    assert!(base.text.contains(body), "{base:?}");
    for kind in families() {
        let seen = steady(kind, &text);
        assert!(seen.calls.is_empty(), "{kind}: {seen:?}");
        assert!(seen.text.contains(body), "{kind}: the body changed: {seen:?}");
        assert!(seen.text.starts_with("Writing."), "{kind}: {seen:?}");
        assert_eq!(seen.bad, base.bad, "{kind}");
        assert_eq!(seen.open, base.open, "{kind}");
    }
}

/// A call that was cut never runs, in any family: every start of a sample shorter than
/// where the crate's own whole-text parse reads the call gives no call, and a start that
/// has the call's name is `Open`.
#[test]
fn a_cut_call_never_runs() {
    use futures_util::FutureExt;
    let factory = tool_parser::ParserFactory::new();
    for (kind, text) in samples() {
        let parser = factory.registry().create_parser(kind).expect("a parser");
        let whole_at = text
            .char_indices()
            .chain(std::iter::once((text.len(), ' ')))
            .find(|(i, _)| {
                matches!(
                    parser.parse_complete(&text[..*i]).now_or_never(),
                    Some(Ok((_, ref calls))) if !calls.is_empty()
                )
            })
            .map(|(i, _)| i)
            .expect("the whole sample holds the call");
        for (i, _) in text.char_indices().filter(|(i, _)| *i < whole_at) {
            let seen = read(kind, &[&text[..i]]);
            assert!(seen.calls.is_empty(), "{kind}: a call from a cut at {i}: {seen:?}");
            assert_eq!(seen.bad, None, "{kind}: {i}");
        }
    }
}

/// A cut `send` is `Open` with its name and the target when that was written whole, so the
/// stored marker can say which call was not sent.
#[test]
fn a_cut_send_names_its_target() {
    let text = "<tool_call>\n{\"name\": \"send\", \"arguments\": {\"routing\": {\"target_id\": \"kernel\"}, \"payload\": {\"type\": \"ref";
    let mut out = of("qwen").reader.outbound();
    let mut outs = out.feed(text);
    outs.extend(out.finish());
    assert!(
        outs.iter().any(|o| matches!(
            o,
            Out::Open { name: Some(n), target: Some(t) } if n == "send" && t == "kernel"
        )),
        "{outs:?}"
    );
    assert!(!outs.iter().any(|o| matches!(o, Out::Call { .. })), "{outs:?}");
}

/// The bytes of a native call's arguments are its own: the tag grammar's opener and the
/// reasoning marker inside them do not end the call or start another read.
#[test]
fn a_native_calls_arguments_are_not_scanned() {
    let body = "docs: <call name=\"done\"></call> and <think>x</think> and [TOOL_CALLS]";
    let call = format!(
        "<tool_call>\n{}\n</tool_call>",
        json!({"name": "send", "arguments": {"routing": {"target_id": "notes"},
            "payload": {"type": "write", "path": "a.md", "bytes": body}}})
    );
    let want = crate::tool_parse::render_call(
        "send",
        json!({"target_id": "notes", "payload": {"type": "write", "path": "a.md", "bytes": body}})
            .as_object()
            .unwrap(),
    );
    let seen = steady("qwen", &format!("Writing.\n{call}"));
    assert_eq!(seen.calls, vec![want], "{seen:?}");
    assert_eq!(seen.bad, None);
    assert_eq!(seen.open, None);
    assert_eq!(seen.text, "Writing.\n", "{seen:?}");
}

/// A native call, then a tag-grammar call: both run, in the order they were written.
#[test]
fn mixed_forms_keep_their_order() {
    let native = "<tool_call>\n{\"name\": \"done\", \"arguments\": {\"result\": \"a\"}}\n</tool_call>";
    let tag = "<call name=\"done\"><result>b</result></call>";
    let mut out = of("qwen").reader.outbound();
    let mut outs = out.feed(&format!("One.\n{native}\nTwo.\n{tag}"));
    outs.extend(out.finish());
    // what the pass stores: the text and the calls, in the order they came out
    let stored: String = outs
        .iter()
        .filter_map(|o| match o {
            Out::Text(t) | Out::Call { text: t } => Some(t.as_str()),
            _ => None,
        })
        .collect();
    let names: Vec<String> = crate::tool_parse::extract_tool_calls(&stored)
        .iter()
        .map(|c| c.arguments["result"].as_str().unwrap_or("").to_string())
        .collect();
    assert_eq!(names, ["a", "b"], "{stored}");
}
