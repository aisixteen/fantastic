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
