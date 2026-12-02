use super::*;

/// A corpus of OUR calls: simple and complex routing, every JSON type, hostile text, several per turn.
fn corpus() -> Vec<(String, Vec<Call>)> {
    let c = |n: &str, a: Value| Call { name: n.into(), arguments: a };
    let rt = |t: &str| json!({"target_id": t});
    let payloads = vec![
        json!({"type":"read","path":"tests/decimal.rs","offset":200,"limit":140}),
        json!({"type":"reflect","tier":"detailed"}),
        json!({"type":"write","path":"src/lib.rs","bytes":"use std::ops::Add;\n\n#[derive(Debug)]\npub struct Decimal { digits: Vec<u8>, neg: bool }\n"}),
        json!({"type":"edit","path":"src/lib.rs","old":"a < b && c > d","new":"a <= b || \"x\" == 'y'"}),
        json!({"type":"start","command":"cargo","args":["test","--","--include-ignored"]}),
        json!({"type":"tail","job_id":7,"n":null,"follow":true,"ratio":0.25,"neg":-3}),
        json!({"type":"persist_record","id":"cell_1","record":{"x":10,"y":-2.5,"tags":["a","b"],"meta":{}}}),
        json!({"type":"send","text":"Привіт ✓ 😀 «quotes» \t tab\nnew line"}),
        json!({"type":"grep","pattern":"fn \\w+\\(","glob":"**/*.rs"}),
        json!({"type":"note","text":"","empty_list":[],"empty_obj":{},"zero":0,"no":false}),
        json!({"type":"big","text":"x".repeat(4000)}),
    ];
    let routes = [rt("editor"), json!({"target_id":"6f1c2a9e|lead","via":["canvas_root","web"],"reply_to":{"agent":"w1","tag":"t-9"}}), rt("user/canvas_root/files")];
    let mut v: Vec<(String, Vec<Call>)> = payloads
        .iter()
        .enumerate()
        .map(|(i, p)| (format!("send#{i}"), vec![c("send", json!({"routing": routes[i % routes.len()], "payload": p}))]))
        .collect();
    v.push(("done".into(), vec![c("done", json!({}))]));
    v.push(("stop".into(), vec![c("stop", json!({"reason": "3 attempts failed: <bad> & \"quoted\""}))]));
    v.push(("two".into(), vec![c("send", json!({"routing": rt("a"), "payload": {"type": "status", "job_id": 7}})), c("send", json!({"routing": rt("b"), "payload": {"type": "tail", "job_id": 7}}))]));
    v.push(("three".into(), vec![c("send", json!({"routing": rt("a"), "payload": {"type": "read", "path": "a"}})), c("send", json!({"routing": rt("b"), "payload": {"type": "read", "path": "b"}})), c("done", json!({}))]));
    v
}

/// EVERY declared dialect and the default: render each corpus call in the dialect and
/// parse it back; it must be the very call.
#[test]
fn every_dialect_round_trips_our_calls() {
    let mut models: Vec<&str> = DIALECTS.iter().map(|(_, frags, _)| frags[0]).collect();
    models.push("some-unknown-model");
    let mut bad = vec![];
    for m in models {
        let d = for_model(m);
        for (label, calls) in corpus() {
            let out = (d.render)(&calls).and_then(|text| (d.parse)(&text).map(|(_, got)| (text, got)));
            match out {
                Ok((_, got)) if got == calls => {}
                Ok((text, got)) => bad.push(format!("{} [{label}]: got {got:?}\n  text: {}", d.id, text.chars().take(300).collect::<String>())),
                Err(e) => bad.push(format!("{} [{label}]: {e}", d.id)),
            }
        }
    }
    assert!(bad.is_empty(), "{} failures:\n{}", bad.len(), bad.join("\n"));
}

#[test]
fn a_model_id_picks_its_dialect() {
    for (model, id) in [
        ("qwen3.8-flash-next-iq3_s", "qwen38"),
        ("Qwen/Qwen3-8B", "qwen3"),
        ("Qwen3-Coder-30B", "qwen3coder"),
        ("inkling-2-mini", "inkling"),
        ("gemma-4-27b-it", "gemma4"),
        ("GLM-4.7", "glm47"),
        ("deepseek-v3.1", "deepseek_v31"),
        ("claude-opus", "json"),
        ("gemini-3-pro", "json"),
        ("gpt-5", "json"),
    ] {
        assert_eq!(for_model(model).id, id, "{model}");
    }
}

/// THE REVERSE: the text a dialect renders, parsed and rendered again, is the very text
/// (history shown to the model is stable however often it is re-rendered).
#[test]
fn every_dialect_round_trips_its_own_text() {
    let mut models: Vec<&str> = DIALECTS.iter().map(|(_, frags, _)| frags[0]).collect();
    models.push("some-unknown-model");
    let mut bad = vec![];
    for m in models {
        let d = for_model(m);
        for (label, calls) in corpus() {
            let r = (d.render)(&calls).and_then(|t1| {
                let (_, back) = (d.parse)(&t1)?;
                let t2 = (d.render)(&back)?;
                Ok((t1, t2))
            });
            match r {
                Ok((t1, t2)) if t1 == t2 => {}
                Ok((t1, t2)) => bad.push(format!("{} [{label}]: text changed\n  1: {}\n  2: {}", d.id, t1.chars().take(200).collect::<String>(), t2.chars().take(200).collect::<String>())),
                Err(e) => bad.push(format!("{} [{label}]: {e}", d.id)),
            }
        }
    }
    assert!(bad.is_empty(), "{} failures:\n{}", bad.len(), bad.join("\n"));
}

/// One stored turn: what history keeps (our calls, never a dialect's text).
enum Turn {
    User(String),
    Model(Vec<Call>),
}

/// The context a model of `model` is sent: every turn rendered in its dialect.
fn context(model: &str, turns: &[Turn]) -> String {
    let d = for_model(model);
    turns
        .iter()
        .map(|t| match t {
            Turn::User(s) => format!("[user]{s}"),
            Turn::Model(calls) => format!("[model]{}", (d.render)(calls).expect("renders")),
        })
        .collect()
}

/// A model of `model` answers with `calls`: it writes them in its own dialect, the reply is
/// parsed, and history stores what came back.
fn answer(model: &str, calls: &[Call]) -> Turn {
    let d = for_model(model);
    let text = (d.render)(calls).expect("renders");
    let (_, got) = (d.parse)(&text).expect("parses");
    assert_eq!(got, calls, "{model}: the reply parses to the calls it was written from");
    Turn::Model(got)
}

/// THE CACHE: the model changes mid-chat (Claude → Qwen → Claude, and the other ways) while
/// turns keep being added. Back on a model, the context it was sent before is a byte-identical
/// prefix of the one it is sent now, so its provider's prompt cache still hits.
#[test]
fn a_model_switch_keeps_each_models_context_a_byte_identical_prefix() {
    let calls: Vec<Vec<Call>> = corpus().into_iter().map(|(_, c)| c).collect();
    for seq in [
        ["claude-sonnet-5-5", "qwen3.8-flash-next-iq3_s", "claude-sonnet-5-5"],
        ["qwen3.8-flash-next-iq3_s", "claude-sonnet-5-5", "qwen3.8-flash-next-iq3_s"],
        ["gemma-4-27b-it", "glm-4.7", "gemma-4-27b-it"],
        ["deepseek-v3.1", "claude-sonnet-5-5", "deepseek-v3.1"],
    ] {
        let mut turns: Vec<Turn> = vec![];
        let mut seen: Vec<(&str, String)> = vec![];
        for (step, model) in seq.iter().enumerate() {
            // this model's stretch: a few user turns and answers, each with calls
            for k in 0..3 {
                let i = (step * 3 + k) % calls.len();
                turns.push(Turn::User(format!("step {step} turn {k}")));
                turns.push(answer(model, &calls[i]));
                let now = context(model, &turns);
                for (m, before) in &seen {
                    if m == model {
                        assert!(now.starts_with(before.as_str()), "{seq:?}: {model}'s context changed under its cache at step {step}");
                    }
                }
                seen.push((model, now));
            }
        }
        // every model in the chat, rendered again now, still extends what it was sent
        for (m, before) in &seen {
            assert!(context(m, &turns).starts_with(before.as_str()), "{seq:?}: {m}");
        }
    }
}
