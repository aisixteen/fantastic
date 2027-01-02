//! What a row carries about itself (#618, #619): its `attributes` map: `ts` and
//! `source` on every row; `used`, `window` (#766), `parts` (a delta, a full list on
//! a checkpoint), `totals`, `model`, `provider` and `cost` on the assistant row.
//! Returned whole by `rows` and `history` to people and tools (the chat's own model
//! gets the visible set), never part of a request, whatever keys it holds. The
//! totals are validated against what the provider was sent and what it reported.

use super::*;
use crate::provider::ProviderReport;

const GO: &str = r#"ok"#;

fn passes(n: usize) -> Vec<Vec<ScriptEvent>> {
    (0..n).map(|_| pass(GO)).collect()
}

async fn ask(kernel: &Arc<Kernel>, agent: &AgentId, payload: Value) -> Value {
    crate::tests::settled(
        kernel,
        fantastic_kernel::test_support::send_settled(
            kernel,
            vec![Item::new(agent.clone(), payload)],
        ),
    )
    .await
    .remove(0)
    .result
}

async fn say(kernel: &Arc<Kernel>, agent: &AgentId, text: &str) {
    let r = ask(
        kernel,
        agent,
        json!({"type": "send", "client_id": "cli", "text": text}),
    )
    .await;
    assert!(r.get("error").is_none(), "{r}");
}

async fn rows(kernel: &Arc<Kernel>, agent: &AgentId) -> Vec<Value> {
    let r = ask(kernel, agent, json!({"type": "rows"})).await;
    r["rows"].as_array().cloned().unwrap_or_default()
}

/// The parts of the request `messages` (in flight) make under the default type.
fn parts_of_default(agent: &AgentId, messages: &[Value]) -> Vec<Value> {
    let decl = crate::model_format::of(crate::model_format::DEFAULT);
    let sent = crate::model_format::map::messages(decl, agent.as_str(), messages);
    crate::assembly::request_parts(decl, messages, &sent)
}

/// The newest assistant row.
async fn last_answer(kernel: &Arc<Kernel>, agent: &AgentId) -> Value {
    rows(kernel, agent)
        .await
        .into_iter()
        .rev()
        .find(|r| r["role"] == "assistant")
        .expect("an assistant row")
}

/// The full parts list of every assistant row that has one, replayed from its deltas:
/// each row's `prev` names the row before it and its digest is the replayed list's.
fn replay(rows: &[Value]) -> Vec<(Value, Vec<Value>)> {
    let mut out: Vec<(Value, Vec<Value>)> = Vec::new();
    for r in rows
        .iter()
        .filter(|r| r["role"] == "assistant" && r["attributes"].get("parts").is_some())
    {
        let parts = &r["attributes"]["parts"];
        let prev = out
            .last()
            .map(|(row, list)| (row["id"].clone(), list.clone()));
        if parts["full"] != json!(true) {
            let (prev_id, _) = prev.clone().expect("a delta needs a row before it");
            assert_eq!(parts["prev"], prev_id, "{parts}");
        }
        let list = crate::row_attrs::apply(&prev.map(|p| p.1).unwrap_or_default(), parts);
        assert_eq!(
            parts["digest"],
            json!(crate::row_attrs::digest(&list)),
            "{parts}"
        );
        out.push((r.clone(), list));
    }
    out
}

fn names(parts: &[Value]) -> Vec<String> {
    parts
        .iter()
        .map(|p| p["part"].as_str().unwrap().to_string())
        .collect()
}

fn part<'a>(parts: &'a [Value], name: &str) -> &'a Value {
    parts
        .iter()
        .find(|p| p["part"] == name)
        .unwrap_or_else(|| panic!("no {name} in {parts:?}"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_assistant_row_keeps_used_and_every_row_a_ts() {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_kernel(&tmp, "ra_usage").await;
    let s = script(&agent, passes(2), Duration::ZERO);
    *s.report.lock().unwrap() = ProviderReport {
        prompt_tokens: Some(1000),
        completion_tokens: Some(40),
        cache_read: Some(600),
        cache_write: Some(300),
        stop_reason: None,
    };
    say(&kernel, &agent, "go").await;
    let all = rows(&kernel, &agent).await;
    assert!(all.len() >= 2, "{all:?}");
    for r in &all {
        assert!(
            r["attributes"]["ts"].as_f64().is_some_and(|t| t > 0.0),
            "no ts: {r}"
        );
    }
    let answer = last_answer(&kernel, &agent).await;
    assert_eq!(
        answer["attributes"]["used"]["pass"]["pass"]["accepted"],
        json!({"prompt": 100, "completion": 40, "cache_read": 600, "cache_write": 300})
    );
    assert_eq!(
        answer["attributes"]["window"],
        json!({"prompt": 100, "cache_read": 600, "cache_write": 300})
    );
    // `history` returns them too
    let h = ask(&kernel, &agent, json!({"type": "history"})).await;
    let digest = h["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["role"] == "assistant")
        .unwrap();
    assert_eq!(digest["attributes"], answer["attributes"]);
    assert!(h["rows"][0]["attributes"]["ts"].is_number(), "{h}");

    // an endpoint with no cache counts: absent from `used` and the window, never 0
    *s.report.lock().unwrap() = ProviderReport {
        prompt_tokens: Some(1000),
        completion_tokens: Some(40),
        ..Default::default()
    };
    say(&kernel, &agent, "again").await;
    let answer = last_answer(&kernel, &agent).await;
    assert_eq!(
        answer["attributes"]["used"]["pass"]["pass"]["accepted"],
        json!({"prompt": 1000, "completion": 40})
    );
    assert_eq!(answer["attributes"]["window"], json!({"prompt": 1000}));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_endpoint_that_reports_nothing_counts_nothing() {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_kernel(&tmp, "ra_none").await;
    let _s = script(&agent, passes(1), Duration::ZERO);
    say(&kernel, &agent, "go").await;
    let answer = last_answer(&kernel, &agent).await;
    let zero = json!({"prompt": 0, "completion": 0});
    assert_eq!(
        answer["attributes"]["used"]["pass"]["total"], zero,
        "{answer}"
    );
    assert!(answer["attributes"].get("window").is_none(), "{answer}");
    assert!(answer["attributes"].get("cost").is_none(), "{answer}");
    assert_eq!(
        answer["attributes"]["parts"]["full"],
        json!(true),
        "{answer}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_parts_follow_the_request_and_the_request_is_unchanged() {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_kernel(&tmp, "ra_parts").await;
    let s = script(&agent, passes(2), Duration::ZERO);
    say(&kernel, &agent, "go").await;
    let first = replay(&rows(&kernel, &agent).await).pop().unwrap().1;
    assert_eq!(names(&first), ["self_reflect", "verb_docs", "new_input"]);
    say(&kernel, &agent, "again").await;
    let second = replay(&rows(&kernel, &agent).await).pop().unwrap().1;
    assert_eq!(
        names(&second),
        ["self_reflect", "verb_docs", "row", "row", "new_input"]
    );
    let all = rows(&kernel, &agent).await;
    let (user, answer) = (&all[0], &all[1]);
    let held: Vec<&Value> = second.iter().filter(|p| p["part"] == "row").collect();
    assert_eq!(held[0]["ref"], user["id"]);
    assert_eq!(held[0]["form"], "whole");
    assert_eq!(held[1]["ref"], answer["id"]);
    // the same text, the same hash: the first pass's new input is the user row now,
    // its content and nothing else
    assert_eq!(held[0]["hash"], part(&first, "new_input")["hash"]);
    let user_text = user["content"].as_str().unwrap();
    assert_eq!(held[0]["bytes"], json!(user_text.len()));
    assert_eq!(user_text, "go");
    for p in &second {
        let hash = p["hash"].as_str().unwrap();
        assert!(hash.len() == 16 && hash.bytes().all(|b| b.is_ascii_hexdigit()));
    }

    // THE REQUEST: role and content (and the agent's cache mark), the system block
    // exactly the pieces end to end, the history as the rows hold it
    let sent = s.request_messages(1);
    for m in &sent {
        let keys: Vec<&String> = m
            .as_object()
            .unwrap()
            .keys()
            .filter(|k| *k != crate::caching::CACHE_MARK)
            .collect();
        assert_eq!(keys, ["role", "content"], "{m}");
    }
    let system = sent[0]["content"].as_str().unwrap();
    let pieces: usize = ["self_reflect", "verb_docs"]
        .iter()
        .map(|n| part(&second, n)["bytes"].as_u64().unwrap() as usize)
        .sum();
    assert_eq!(
        system.len(),
        pieces + 2,
        "one blank line between the pieces"
    );
    assert_eq!(sent[1], json!({"role": "user", "content": user["content"]}));
    assert_eq!(sent[2]["content"], answer["content"]);
    assert_eq!(
        sent[3],
        json!({"role": "user", "content": all[2]["content"], "cache_mark": true}),
        "the tail carries the mark"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stored_row_maps_the_same_on_every_request() {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_kernel(&tmp, "ra_ts_head").await;
    // each pass takes 150 ms, so a ts taken before the pass is told from one taken after
    let s = script(&agent, passes(3), Duration::from_millis(150));
    for text in ["go", "again", "third"] {
        // ONE CHAIN PER AGENT (#227): a send while the last chain is still alive is held
        // and answered by a wake pass; each pass here is its own chain
        assert!(
            crate::state::until_quiet(&kernel, &agent, Duration::from_secs(10)).await,
            "the chain never ended"
        );
        say(&kernel, &agent, text).await;
    }
    let all = rows(&kernel, &agent).await;
    let reqs: Vec<Vec<Value>> = (0..3).map(|i| s.request_messages(i)).collect();
    let content = |m: &Value| m["content"].as_str().unwrap().to_string();
    // the new input is the row it becomes, written with the ts taken for the request
    for (i, text) in ["go", "again", "third"].iter().enumerate() {
        let row = all
            .iter()
            .find(|r| r["role"] == "user" && r["content"] == *text)
            .unwrap();
        let sent = content(reqs[i].last().unwrap());
        assert_eq!(sent, *text, "request {i}");
        // its ts was taken when the request was built, not when the row was saved: the
        // answer, saved with it after the pass, is a whole pass later
        let at = all.iter().position(|r| r == row).unwrap();
        let answer = all[at..].iter().find(|r| r["role"] == "assistant").unwrap();
        let ts = |r: &Value| r["attributes"]["ts"].as_f64().unwrap();
        assert!(ts(answer) - ts(row) >= 0.15, "request {i}: {row} {answer}");
    }
    // A STORED ROW MAPS THE SAME ON EVERY REQUEST: what request n sent after its
    // system block opens request n+1 byte for byte; the system block itself too
    for n in 0..2 {
        assert_eq!(
            content(&reqs[n][0]),
            content(&reqs[n + 1][0]),
            "request {n}"
        );
        let (a, b) = (&reqs[n][1..], &reqs[n + 1][1..]);
        let a: Vec<String> = a.iter().map(content).collect();
        let b: Vec<String> = b[..a.len()].iter().map(content).collect();
        assert_eq!(a, b, "request {n} → {}", n + 1);
    }
}

/// An attempt with a broken call is re-asked inside its pass (#795): the pass keeps ONE
/// incoming row, with the ts taken for its first request, and the re-ask's request
/// shows that row as the first request did.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_dead_pass_keeps_the_ts_of_its_request() {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_kernel(&tmp, "ra_dead_ts").await;
    // each request takes 150 ms, so a ts taken before the first is told from one after
    let s = script(
        &agent,
        vec![pass(r#"{"name":"nope","arguments":{}}"#), pass(GO)],
        Duration::from_millis(150),
    );
    let t0 = crate::helpers::now_secs();
    let r = ask(
        &kernel,
        &agent,
        json!({"type": "send", "client_id": "cli", "text": "go"}),
    )
    .await;
    assert_eq!(r["accepted"], json!(true), "{r}");
    assert_eq!(crate::tests::last_answer(&kernel, &agent).await, GO);
    assert_eq!(
        s.passes_served(),
        2,
        "the broken attempt was not re-asked"
    );
    assert!(
        crate::state::until_quiet(&kernel, &agent, Duration::from_secs(10)).await,
        "the chain never ended"
    );
    let all = rows(&kernel, &agent).await;
    let users: Vec<&Value> = all
        .iter()
        .filter(|r| r["role"] == "user" && r["kind"] != "attempt")
        .collect();
    assert_eq!(users.len(), 1, "{all:#?}");
    let go = users[0];
    assert_eq!(go["content"], "go");
    let first = s.request_messages(0);
    let shown = go["content"].clone();
    assert_eq!(first.last().unwrap()["content"], json!(shown));
    let again = s.request_messages(1);
    assert!(
        again.iter().any(|m| m["content"] == json!(shown)),
        "{again:#?}"
    );
    // its ts was taken when the first request was built, before either request ran
    let ts = go["attributes"]["ts"].as_f64().unwrap();
    assert!(ts - t0 < 0.15, "{go}");
}

#[tokio::test]
async fn two_identical_builds_give_the_same_parts_and_a_changed_prompt_only_its_own() {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_kernel(&tmp, "ra_hash").await;
    let build = |prompt: &'static str| {
        let (kernel, agent) = (kernel.clone(), agent.clone());
        async move {
            // the record's prompt: a send carries none
            let r = ask(
                &kernel,
                &AgentId::from("kernel_state"),
                json!({"type": "update_agent", "id": agent.as_str(), "system_prompt": prompt}),
            )
            .await;
            assert!(r.get("error").is_none(), "{r}");
            // the block is fixed for a run (#868): the edit lands at a restart
            crate::state::drop_state(&kernel, &agent);
            let state = crate::state::state_for(&kernel, &agent);
            fantastic_kernel::test_support::as_agent(
                agent.clone(),
                crate::assembly::assemble_messages(
                    &agent,
                    &state,
                    &kernel,
                    "c",
                    crate::caching::Caching::ProviderCache,
                ),
            )
            .await
            .map(|(m, _)| parts_of_default(&agent, &m))
            .expect("assemble")
        }
    };
    let a = build("ROLE-A {howto}").await;
    assert_eq!(a, build("ROLE-A {howto}").await);
    let b = build("ROLE-B {howto}").await;
    assert_eq!(a.len(), b.len());
    assert_ne!(a[0]["hash"], b[0]["hash"], "system_text changed");
    assert_eq!(a[0]["part"], "system_text");
    assert_eq!(a[1..], b[1..], "nothing else changed");
}

/// The prompt FILE's piece is named `prompt_file`, and changing only that file changes
/// only its hash.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_changed_prompt_file_changes_only_the_prompt_file_part() {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_kernel(&tmp, "ra_file").await;
    let dir = tmp.path().join(".fantastic");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("prompt.md");
    std::fs::write(&path, "FILE-A {howto}").unwrap();
    let view = name_prompt_view(&kernel, &agent, "prompt.md").await;
    let mut changes = watch_view(&kernel, &view, "ra_file").await;
    let _s = script(&agent, passes(12), Duration::ZERO);
    say(&kernel, &agent, "go").await;
    let before = replay(&rows(&kernel, &agent).await).pop().unwrap().1;
    assert_eq!(
        names(&before),
        ["prompt_file", "verb_docs", "new_input"],
        "{before:?}"
    );
    std::fs::write(&path, "FILE-B {howto}").unwrap();
    // the view's `changed` event shows the edit was taken; the loader marks the file stale
    // on it and a later pass reads it again
    next_change(&mut changes, "prompt.md").await;
    let mut after = before.clone();
    for _ in 0..10 {
        crate::state::drop_state(&kernel, &agent);
        say(&kernel, &agent, "go").await;
        after = replay(&rows(&kernel, &agent).await).pop().unwrap().1;
        if part(&after, "prompt_file")["hash"] != part(&before, "prompt_file")["hash"] {
            break;
        }
    }
    assert_ne!(
        part(&after, "prompt_file")["hash"],
        part(&before, "prompt_file")["hash"],
        "the edited file never reached a request"
    );
    assert_eq!(
        part(&after, "prompt_file")["hash"],
        json!(crate::row_attrs::short_hash("FILE-B ")),
    );
    assert_eq!(part(&after, "verb_docs"), part(&before, "verb_docs"));
    assert!(!names(&after).contains(&"system_text".to_string()));
}

/// The hash is the first 16 hex digits of the text's SHA-256.
#[test]
fn the_hash_is_the_first_sixteen_hex_digits_of_the_sha256() {
    // SHA-256("abc") = ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad
    assert_eq!(crate::row_attrs::short_hash("abc"), "ba7816bf8f01cfea");
    // SHA-256("") = e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855
    assert_eq!(crate::row_attrs::short_hash(""), "e3b0c44298fc1c14");
}

// ---- the delta, the checkpoints, the totals ----

/// A request's parts as `build` takes them: `{part, ref?, form?, bytes, hash}`.
fn entry(part: &str, id: Option<i64>, form: Option<&str>, text: &str) -> Value {
    let mut e = json!({"part": part});
    if let Some(id) = id {
        e["ref"] = json!(id);
    }
    if let Some(f) = form {
        e["form"] = json!(f);
    }
    e["bytes"] = json!(text.len());
    e["hash"] = json!(crate::row_attrs::short_hash(text));
    e
}

#[test]
fn the_parts_are_a_delta_with_a_checkpoint_every_fifty_requests() {
    use crate::row_attrs::{build, CHECKPOINT_EVERY};
    assert_eq!(CHECKPOINT_EVERY, 50);
    let mut prev = None;
    let mut grown: Vec<Value> = vec![entry("system_text", None, None, "sys")];
    for i in 0..120i64 {
        // each request adds one row and the new input changes
        grown.push(entry("row", Some(i), Some("whole"), "a row"));
        let mut full = grown.clone();
        full.push(entry("new_input", None, None, &format!("input {i}")));
        let before = prev.clone();
        let (parts, _, next) = build(prev.as_ref(), None, 1000 + i, full.clone());
        let checkpoint = i % 50 == 0;
        assert_eq!(
            parts["full"] == json!(true),
            checkpoint,
            "request {i}: {parts}"
        );
        if !checkpoint {
            assert_eq!(parts["prev"], json!(999 + i));
            // the delta is small: one row added, the new input swapped
            assert_eq!(parts["add"].as_array().unwrap().len(), 1, "{parts}");
            let before: crate::row_attrs::PrevRequest = before.unwrap();
            assert_eq!(crate::row_attrs::apply(&before.list, &parts), full);
        }
        assert_eq!(parts["digest"], json!(crate::row_attrs::digest(&full)));
        prev = Some(next);
    }
}

#[test]
fn the_totals_count_bytes_per_part_and_the_folds_recalls_and_refolds() {
    use crate::row_attrs::build;
    let mk = |form: &str, input: &str| {
        vec![
            entry("system_text", None, None, "sys"),
            entry("row", Some(7), Some(form), "0123456789"),
            entry("new_input", None, None, input),
        ]
    };
    let (_, t1, p1) = build(None, None, 1, mk("whole", "ab"));
    assert_eq!(t1["requests"], 1);
    assert_eq!(
        t1["bytes"],
        json!({"system_text": 3, "row": 10, "new_input": 2})
    );
    assert_eq!(
        [&t1["folds"], &t1["recalls"], &t1["refolds"]],
        [&json!(0), &json!(0), &json!(0)]
    );
    // whole -> anchor: a fold
    let (_, t2, p2) = build(Some(&p1), None, 2, mk("anchor", "abc"));
    assert_eq!(
        t2["bytes"],
        json!({"system_text": 6, "row": 20, "new_input": 5})
    );
    assert_eq!(
        (
            t2["folds"].clone(),
            t2["recalls"].clone(),
            t2["refolds"].clone()
        ),
        (json!(1), json!(0), json!(0))
    );
    // anchor -> cut: a refold
    let (_, t3, p3) = build(Some(&p2), None, 3, mk("cut", "abc"));
    assert_eq!(
        (
            t3["folds"].clone(),
            t3["recalls"].clone(),
            t3["refolds"].clone()
        ),
        (json!(1), json!(0), json!(1))
    );
    // cut -> whole: a recall
    let (_, t4, _) = build(Some(&p3), None, 4, mk("whole", "abc"));
    assert_eq!(
        (
            t4["folds"].clone(),
            t4["recalls"].clone(),
            t4["refolds"].clone()
        ),
        (json!(1), json!(1), json!(1))
    );
    assert_eq!(t4["requests"], 4);
    // a restart keeps counting from the totals of the newest stored row
    let (_, t5, _) = build(None, Some(t4.clone()), 5, mk("whole", "abc"));
    assert_eq!(t5["requests"], 5);
    assert_eq!(t5["bytes"]["system_text"], json!(15));
}

#[test]
fn a_new_row_first_sent_in_anchor_form_counts_as_a_fold() {
    use crate::row_attrs::build;
    let mk = |rows: &[(i64, &str)], input: &str| {
        let mut v = vec![entry("system_text", None, None, "sys")];
        for (id, form) in rows {
            v.push(entry("row", Some(*id), Some(form), "body"));
        }
        v.push(entry("new_input", None, None, input));
        v
    };
    let (_, t1, p1) = build(None, None, 1, mk(&[(1, "whole")], "big reply"));
    // the large reply is now a stored row, sent already as an anchor
    let (_, t2, p2) = build(
        Some(&p1),
        None,
        2,
        mk(&[(1, "whole"), (2, "anchor")], "next"),
    );
    assert_eq!(t1["folds"], json!(0));
    assert_eq!(t2["folds"], json!(1), "{t2}");
    // the anchor row staying anchor, and a new whole row, count nothing more
    let (_, t3, _) = build(
        Some(&p2),
        None,
        3,
        mk(&[(1, "whole"), (2, "anchor"), (3, "whole")], "more"),
    );
    assert_eq!(
        (
            t3["folds"].clone(),
            t3["recalls"].clone(),
            t3["refolds"].clone()
        ),
        (json!(1), json!(0), json!(0))
    );
}

/// A synthetic run through every part form and every move the counters know: bodies
/// folded, recalled and refolded again, a thought recalled and refolded, a recall reply
/// refolded, a prompt that changes once, a row dropped by a compaction. Each request's
/// full list is walked back from the deltas and must equal the list built, with the
/// digest, the bytes and the counts the script says.
#[test]
fn a_synthetic_run_through_every_form_replays_from_its_deltas_to_the_scripted_counts() {
    use crate::row_attrs::{apply, build, digest};
    let row = |id: i64, form: &str, text: &str| entry("row", Some(id), Some(form), text);
    let sys = |prompt: &str| {
        vec![
            entry("system_text", None, None, "sys"),
            entry("prompt_file", None, None, prompt),
            entry("verb_docs", None, None, "docs"),
        ]
    };
    // (rows, prompt file text, new input), and the counts expected AFTER the request
    #[allow(clippy::type_complexity)]
    let script: Vec<(Vec<Value>, &str, [u64; 3])> = vec![
        // 1: two bodies whole
        (
            vec![row(1, "whole", "big one"), row(2, "whole", "big two")],
            "P1",
            [0, 0, 0],
        ),
        // 2: body 1 folded to an anchor, a thought row appears under its marker
        (
            vec![
                row(1, "anchor", "a1"),
                row(2, "whole", "big two"),
                row(3, "thought", "t3 whole"),
            ],
            "P1",
            [1, 0, 0],
        ),
        // 3: body 1 recalled whole (a recall reply row 4 arrives whole)
        (
            vec![
                row(1, "whole", "big one"),
                row(2, "whole", "big two"),
                row(3, "thought", "t3 whole"),
                row(4, "whole", "recall reply"),
            ],
            "P1",
            [1, 1, 0],
        ),
        // 4: body 1 refolded, recall reply 4 refolded (whole -> anchor)
        (
            vec![
                row(1, "anchor", "a1"),
                row(2, "whole", "big two"),
                row(3, "thought", "t3 whole"),
                row(4, "anchor", "a4"),
            ],
            "P1",
            [3, 1, 0],
        ),
        // 5: body 1 recalled a second time, the thought reduced to its anchor (a refold)
        (
            vec![
                row(1, "whole", "big one"),
                row(2, "whole", "big two"),
                row(3, "anchor", "t3 anchor"),
                row(4, "anchor", "a4"),
            ],
            "P1",
            [3, 2, 1],
        ),
        // 6: the thought anchor is cut (anchor -> cut: a refold); the prompt file changes once
        (
            vec![
                row(1, "whole", "big one"),
                row(2, "whole", "big two"),
                row(3, "cut", "t3 cut"),
                row(4, "anchor", "a4"),
            ],
            "P2",
            [3, 2, 2],
        ),
        // 7: a compaction drops rows 1 and 2
        (
            vec![row(3, "cut", "t3 cut"), row(4, "anchor", "a4")],
            "P2",
            [3, 2, 2],
        ),
        // 8: a large reply arrives already folded
        (
            vec![
                row(3, "cut", "t3 cut"),
                row(4, "anchor", "a4"),
                row(5, "anchor", "a5"),
            ],
            "P2",
            [4, 2, 2],
        ),
    ];
    let mut prev: Option<crate::row_attrs::PrevRequest> = None;
    let mut walked: Vec<Value> = Vec::new();
    let mut bytes: std::collections::BTreeMap<String, u64> = Default::default();
    let mut last_prompt = "";
    for (i, (rows, prompt, counts)) in script.iter().enumerate() {
        let mut full = sys(prompt);
        full.extend(rows.iter().cloned());
        full.push(entry("new_input", None, None, &format!("input {i}")));
        let id = 100 + i as i64;
        let (parts, totals, next) = build(prev.as_ref(), None, id, full.clone());
        // THE WALK: the list rebuilt from the previous one and the delta
        walked = apply(&walked, &parts);
        assert_eq!(walked, full, "request {i}: {parts}");
        assert_eq!(parts["digest"], json!(digest(&full)), "request {i}");
        // BYTES per part, summed by the walk
        for p in &full {
            *bytes
                .entry(p["part"].as_str().unwrap().to_string())
                .or_default() += p["bytes"].as_u64().unwrap();
        }
        assert_eq!(totals["bytes"], json!(bytes), "request {i}");
        assert_eq!(totals["requests"], json!(i + 1));
        assert_eq!(
            [
                totals["folds"].as_u64().unwrap(),
                totals["recalls"].as_u64().unwrap(),
                totals["refolds"].as_u64().unwrap()
            ],
            *counts,
            "request {i}: {totals}"
        );
        if i > 0 {
            // CHURN: only the prompt file's own part changes in the delta, and only once
            let changed: Vec<&Value> = parts["change"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|c| c["part"] != "row" && c["part"] != "new_input")
                .collect();
            if *prompt != last_prompt {
                assert_eq!(changed.len(), 1, "{parts}");
                assert_eq!(changed[0]["part"], "prompt_file", "{parts}");
            } else {
                assert!(changed.is_empty(), "{parts}");
            }
        }
        if i == 6 {
            let dropped: Vec<&Value> = parts["drop"].as_array().unwrap().iter().collect();
            assert_eq!(dropped.len(), 2, "{parts}");
        }
        last_prompt = prompt;
        prev = Some(next);
    }
}

#[test]
fn a_pass_is_priced_from_the_serving_providers_prices_and_never_as_zero() {
    use crate::row_attrs::{cost, cost_value, PassCost, Running};
    let meta = |v: Value| v.as_object().unwrap().clone();
    let priced = meta(
        json!({"prices": {"m-a": {"input": 3.0, "output": 15.0, "cache_read": 0.3, "cache_write_5m": 3.75}}}),
    );
    let counts = |prompt, completion, cache_read, cache_write| crate::used::Counts {
        prompt,
        completion,
        cache_read: Some(cache_read),
        cache_write: Some(cache_write),
        ..Default::default()
    };
    let usage = counts(200, 50, 600, 200);
    let c = cost(Some(&usage), &priced, "m-a", None).unwrap();
    let v = cost_value(&c, Running::default().plus(&c));
    // by hand: 200*3 + 50*15 + 600*0.3 + 200*3.75 = 600 + 750 + 180 + 750, per million
    assert!((v["usd"].as_f64().unwrap() - 0.00228).abs() < 1e-12, "{v}");
    assert!(
        (v["uncached_usd"].as_f64().unwrap() - 0.0006).abs() < 1e-12,
        "{v}"
    );
    assert!(
        (v["output_usd"].as_f64().unwrap() - 0.00075).abs() < 1e-12,
        "{v}"
    );
    assert!(
        (v["cache_read_usd"].as_f64().unwrap() - 0.00018).abs() < 1e-12,
        "{v}"
    );
    assert!(
        (v["cache_write_usd"].as_f64().unwrap() - 0.00075).abs() < 1e-12,
        "{v}"
    );
    let parts: f64 = [
        "uncached_usd",
        "cache_write_usd",
        "cache_read_usd",
        "output_usd",
    ]
    .iter()
    .map(|k| v[*k].as_f64().unwrap())
    .sum();
    assert!((parts - v["usd"].as_f64().unwrap()).abs() < 1e-15, "{v}");
    assert_eq!(v["prices"]["input"], json!(3.0));
    assert_eq!(v["running"]["usd"], v["usd"], "{v}");
    assert_eq!(v["running"]["priced_passes"], json!(1), "{v}");
    // a dated form of the id takes the entry of the id
    assert!(matches!(
        cost(Some(&usage), &priced, "m-a-20261111", None),
        Some(PassCost::Priced { .. })
    ));
    // no entry for the model: unpriced, and the running totals say so without a 0
    let none = cost(Some(&usage), &priced, "m-b", None).unwrap();
    assert_eq!(none, PassCost::Unpriced);
    assert_eq!(
        cost_value(&none, Running::default().plus(&none)),
        json!({"unpriced": true, "running": {"priced_passes": 0, "unpriced_passes": 1}})
    );
    // a cache count with no cache price and no provider default costs the input price, as in
    // the provider's own usage (#1321): 1000*3 + 50*15, and nothing saved
    let no_cache = meta(json!({"prices": {"m-a": {"input": 3.0, "output": 15.0}}}));
    let PassCost::Priced { cost: flat, .. } = cost(Some(&usage), &no_cache, "m-a", None).unwrap()
    else {
        panic!("the input price prices it");
    };
    assert!((flat.uncached - 3000.0 / 1e6).abs() < 1e-12, "{flat:?}");
    assert!((flat.total() - 3750.0 / 1e6).abs() < 1e-12, "{flat:?}");
    assert_eq!((flat.cache_read, flat.cache_write, flat.saved), (0.0, 0.0, 0.0));
    // the provider's default rates price it (anthropic_backend's: a read 0.1x, a write 1.25x)
    let defaults = crate::prices::cache_defaults_of("anthropic_backend");
    let PassCost::Priced { cost: d, .. } = cost(Some(&usage), &no_cache, "m-a", defaults).unwrap()
    else {
        panic!("the defaults price it");
    };
    assert!((d.total() - (600.0 + 750.0 + 600.0 * 0.3 + 200.0 * 3.75) / 1e6).abs() < 1e-12);
    // the same pass without cache counts is priced
    let plain = counts(200, 50, 0, 0);
    assert!(matches!(
        cost(Some(&plain), &no_cache, "m-a", None),
        Some(PassCost::Priced { .. })
    ));
    // no usage reported: no cost either
    assert!(cost(None, &priced, "m-a", None).is_none());
    assert!(cost(Some(&counts(0, 0, 0, 0)), &priced, "m-a", None).is_none());
}

#[test]
fn the_running_cost_sums_priced_passes_and_is_seeded_from_the_newest_row() {
    use crate::row_attrs::{cost_value, seed_cost, PassCost, Running};
    let pass = |usd: f64| PassCost::Priced {
        cost: crate::prices::Cost {
            uncached: usd,
            ..Default::default()
        },
        entry: json!({}),
    };
    let r = Running::default()
        .plus(&pass(0.5))
        .plus(&PassCost::Unpriced)
        .plus(&pass(0.25));
    assert_eq!((r.priced, r.unpriced), (2, 1));
    assert!((r.cost.total() - 0.75).abs() < 1e-15);
    // a restart reads the newest assistant row that carries the totals
    let row = |cost: Value| json!({"role": "assistant", "attributes": {"cost": cost}});
    let rows = vec![
        row(cost_value(&pass(0.1), Running::default().plus(&pass(0.1)))),
        row(cost_value(&pass(0.2), r)),
        json!({"role": "assistant", "attributes": {}}),
        json!({"role": "user", "content": "x"}),
    ];
    assert_eq!(seed_cost(&rows, "c"), Some(r));
    assert_eq!(seed_cost::<Value>(&[], "c"), None);
}

#[tokio::test]
async fn an_oversized_attributes_map_is_refused_at_write_but_a_checkpoint_is_not() {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_kernel(&tmp, "ra_cap").await;
    let write = |attrs: Value| {
        let (kernel, agent) = (kernel.clone(), agent.clone());
        async move {
            fantastic_kernel::test_support::as_agent(
                agent.clone(),
                crate::memory::save_history(
                    &agent,
                    &kernel,
                    &[json!({"role": "user", "content": "x", "attributes": attrs})],
                ),
            )
            .await
        }
    };
    let e = write(json!({"any_future_key": "y".repeat(9000)}))
        .await
        .unwrap_err();
    assert!(
        e.0.contains("attributes") && e.0.contains("ra_cap") && e.0.contains("8192"),
        "{e}"
    );
    assert!(
        !e.0.contains(&"y".repeat(50)),
        "the value is never in the error"
    );
    // the cap is on the map without its parts: a long chat's checkpoint is kept
    let list: Vec<Value> = (0..400)
        .map(|i| entry("row", Some(i), Some("whole"), "text"))
        .collect();
    write(json!({"any_future_key": "small", "parts": {"full": true, "list": list}}))
        .await
        .expect("a checkpoint is not capped");
}

// ---- the total validation: a scripted run, every figure checked two ways ----

/// One scripted pass: who serves it, with which model, and what the endpoint reports.
struct Pass {
    provider: &'static str,
    model: &'static str,
    report: ProviderReport,
}

fn pass_of(
    provider: &'static str,
    model: &'static str,
    prompt: i64,
    completion: i64,
    cache_read: Option<i64>,
    cache_write: Option<i64>,
) -> Pass {
    Pass {
        provider,
        model,
        report: ProviderReport {
            prompt_tokens: Some(prompt),
            completion_tokens: Some(completion),
            cache_read,
            cache_write,
            stop_reason: None,
        },
    }
}

async fn provider_agent(kernel: &Arc<Kernel>, id: &str, prices: Value) {
    let r = ask(
        kernel,
        &AgentId::from("kernel_state"),
        json!({"type": "create_agent", "parent_id": "kernel", "handler_module": HANDLER_MODULE,
               "id": id, "prices": prices}),
    )
    .await;
    assert!(r.get("error").is_none(), "{r}");
}

/// Sums a count of `used.pass.total` over rows.
fn sum(rows: &[&Value], field: &str) -> i64 {
    rows.iter()
        .map(|r| {
            r["attributes"]["used"]["pass"]["total"][field]
                .as_i64()
                .unwrap_or(0)
        })
        .sum()
}

fn usd(rows: &[&Value]) -> f64 {
    rows.iter()
        .filter_map(|r| r["attributes"]["cost"]["usd"].as_f64())
        .sum()
}

fn unpriced(rows: &[&Value]) -> usize {
    rows.iter()
        .filter(|r| r["attributes"]["cost"]["unpriced"] == json!(true))
        .count()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_totals_of_a_scripted_run_validate_against_the_request_and_the_provider() {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_kernel(&tmp, "ra_total").await;
    never_ask_again(&kernel, &agent).await;
    provider_agent(
        &kernel,
        "prov_a",
        json!({"m-one": {"input": 3.0, "output": 15.0, "cache_read": 0.3, "cache_write_5m": 3.75},
               "m-two": {"input": 1.0, "output": 5.0, "cache_read": 0.1, "cache_write_5m": 1.25}}),
    )
    .await;
    provider_agent(
        &kernel,
        "prov_b",
        json!({"m-three": {"input": 2.0, "output": 10.0}}),
    )
    .await;
    let s = script(&agent, passes(6), Duration::ZERO);
    // a frontend watching the chat (#970): the row event carries each pass's cost
    let mut rx = kernel.ensure_inbox(&AgentId::from("ui_cost_probe"));
    let w = ask(
        &kernel,
        &agent,
        json!({"type": "watch", "watcher": "ui_cost_probe"}),
    )
    .await;
    assert_eq!(w["watching"], json!(true), "{w}");
    // two providers, four models; cache figures scripted per pass (absent, zero, set)
    let run = [
        pass_of("prov_a", "m-one", 1000, 50, Some(600), Some(200)),
        pass_of("prov_a", "m-one", 1500, 80, Some(1000), Some(0)),
        pass_of("prov_a", "m-two", 800, 20, None, None),
        pass_of("prov_b", "m-three", 700, 30, None, None),
        // a model the provider has no price for: unpriced, never 0
        pass_of("prov_b", "m-four", 900, 40, Some(300), None),
        pass_of("prov_a", "m-one", 1200, 60, Some(700), Some(100)),
    ];
    for (i, p) in run.iter().enumerate() {
        let r = ask(
            &kernel,
            &AgentId::from("kernel_state"),
            json!({"type": "update_agent", "id": agent.as_str(), "provider_id": p.provider}),
        )
        .await;
        assert!(r.get("error").is_none(), "{r}");
        *s.report.lock().unwrap() = p.report.clone();
        *s.model.lock().unwrap() = p.model.to_string();
        say(&kernel, &agent, &format!("pass {i}")).await;
    }
    let all = rows(&kernel, &agent).await;
    let answers: Vec<&Value> = all.iter().filter(|r| r["role"] == "assistant").collect();
    assert_eq!(answers.len(), 6);

    // 1. THE PARTS vs THE REQUEST THE PROVIDER GOT: replayed from the deltas, the
    //    bytes of the parts (and the blank lines between the system pieces) are the
    //    bytes of the messages, request by request
    let lists = replay(&all);
    assert_eq!(lists.len(), 6);
    for (i, (_, list)) in lists.iter().enumerate() {
        let sent: usize = s
            .request_messages(i)
            .iter()
            .map(|m| m["content"].as_str().unwrap().len())
            .sum();
        let parts: u64 = list.iter().map(|p| p["bytes"].as_u64().unwrap()).sum();
        // the blank line between two system pieces belongs to neither
        let system = list
            .iter()
            .filter(|p| p["part"] != "row" && p["part"] != "new_input")
            .count();
        assert_eq!(parts as usize + 2 * (system - 1), sent, "request {i}");
        assert_eq!(list.last().unwrap()["part"], "new_input");
    }
    // A SWITCH DROPS NOTHING: the first request after a change of provider or model
    // carries the same parts (by hash), in order, as the one before it, plus the new ones
    for pair in lists.windows(2) {
        let keep = |l: &[Value]| -> Vec<Value> {
            l.iter()
                .filter(|p| p["part"] != "new_input")
                .map(|p| json!([p["part"], p["ref"], p["hash"]]))
                .collect()
        };
        let (before, after) = (keep(&pair[0].1), keep(&pair[1].1));
        assert_eq!(
            after[..before.len()],
            before[..],
            "a part changed across a switch"
        );
    }
    assert_eq!(answers[0]["attributes"]["parts"]["full"], json!(true));
    assert!(answers[1..]
        .iter()
        .all(|r| r["attributes"]["parts"].get("full").is_none()));

    // 2. THE RUNNING TOTALS: each row's are the row before's plus its own request
    let mut bytes: std::collections::BTreeMap<String, u64> = Default::default();
    for (i, (row, list)) in lists.iter().enumerate() {
        for p in list {
            *bytes
                .entry(p["part"].as_str().unwrap().to_string())
                .or_default() += p["bytes"].as_u64().unwrap();
        }
        let t = &row["attributes"]["totals"];
        assert_eq!(t["requests"], json!(i + 1));
        assert_eq!(t["bytes"], json!(bytes), "row {i}");
        assert_eq!(
            [&t["folds"], &t["recalls"], &t["refolds"]],
            [&json!(0), &json!(0), &json!(0)]
        );
    }

    // 3. WHAT SERVED EACH ROW, and what it reported
    for (a, p) in answers.iter().zip(&run) {
        assert_eq!(a["attributes"]["provider"], p.provider);
        assert_eq!(a["attributes"]["model"], p.model);
        assert_eq!(a["attributes"]["source"], agent.as_str());
    }
    // a harness notice is the agent's own text: its source is the agent
    for r in all
        .iter()
        .filter(|r| r["role"] == "user" && r["kind"] != "notice")
    {
        assert_eq!(r["attributes"]["source"], "cli", "{r}");
    }
    assert_eq!(
        answers[1]["attributes"]["used"]["pass"]["total"],
        json!({"prompt": 500, "completion": 80, "cache_read": 1000, "cache_write": 0})
    );
    assert_eq!(
        answers[2]["attributes"]["used"]["pass"]["total"],
        json!({"prompt": 800, "completion": 20})
    );
    assert_eq!(answers[2]["attributes"]["window"], json!({"prompt": 800}));

    // 4. THE TOTAL, and the total grouped by model, by provider, by both: every
    //    group's figures add up to the whole, and to the figures scripted
    let by = |key: &str, value: &str| -> Vec<&Value> {
        answers
            .iter()
            .copied()
            .filter(|r| r["attributes"][key] == value)
            .collect()
    };
    let near = |got: f64, want: f64| assert!((got - want).abs() < 1e-12, "{got} vs {want}");
    for field in ["prompt", "completion", "cache_read", "cache_write"] {
        let total = sum(&answers, field);
        let by_model: i64 = ["m-one", "m-two", "m-three", "m-four"]
            .iter()
            .map(|m| sum(&by("model", m), field))
            .sum();
        let by_provider: i64 = ["prov_a", "prov_b"]
            .iter()
            .map(|p| sum(&by("provider", p), field))
            .sum();
        assert_eq!((by_model, by_provider), (total, total), "{field}");
    }
    assert_eq!(sum(&answers, "prompt"), 200 + 500 + 800 + 700 + 600 + 400);
    assert_eq!(sum(&answers, "completion"), 50 + 80 + 20 + 30 + 40 + 60);
    assert_eq!(sum(&answers, "cache_read"), 600 + 1000 + 300 + 700);
    assert_eq!(sum(&answers, "cache_write"), 200 + 100);
    assert_eq!(sum(&by("model", "m-one"), "prompt"), 1100);
    near(usd(&by("model", "m-one")), 0.00228 + 0.003 + 0.002685);
    near(usd(&by("model", "m-two")), 0.0009);
    near(usd(&by("model", "m-three")), 0.0017);
    assert_eq!(unpriced(&by("model", "m-four")), 1);
    near(
        usd(&by("provider", "prov_a")),
        0.00228 + 0.003 + 0.0009 + 0.002685,
    );
    near(usd(&by("provider", "prov_b")), 0.0017);
    assert_eq!(
        (
            unpriced(&by("provider", "prov_a")),
            unpriced(&by("provider", "prov_b"))
        ),
        (0, 1)
    );
    // the unpriced pass is not 0: it carries no usd at all
    assert!(answers[4]["attributes"]["cost"].get("usd").is_none());
    assert_eq!(
        answers[0]["attributes"]["cost"]["prices"]["cache_write_5m"],
        json!(3.75)
    );

    // 4b. THE CHAT'S RUNNING COST (#970): each row's is the row before's plus its pass;
    //     an unpriced pass is counted, never added as 0
    let mut so_far = 0.0;
    for (i, a) in answers.iter().enumerate() {
        so_far += a["attributes"]["cost"]["usd"].as_f64().unwrap_or(0.0);
        let r = &a["attributes"]["cost"]["running"];
        near(r["usd"].as_f64().unwrap(), so_far);
        let unpriced_so_far = usize::from(i >= 4);
        assert_eq!(r["unpriced_passes"], json!(unpriced_so_far), "row {i}: {r}");
        assert_eq!(
            r["priced_passes"],
            json!(i + 1 - unpriced_so_far),
            "row {i}: {r}"
        );
    }

    // 4c. THE ROW EVENT (#970): once per pass, with the row's cost and running totals
    let mut seen: Vec<Value> = Vec::new();
    while let Some(item) = rx.try_recv() {
        let ev = item.into_payload();
        if ev["type"] == "row"
            && ev["row"]["role"] == "assistant"
            && ev["row"]["kind"] == "assistant"
        {
            seen.push(ev["row"].clone());
        }
    }
    assert_eq!(seen.len(), 6, "{seen:?}");
    for (ev, a) in seen.iter().zip(&answers) {
        assert_eq!(ev["id"], a["id"]);
        assert_eq!(ev["cost"], a["attributes"]["cost"], "{ev}");
        assert!(ev.get("content").is_none(), "still content-free: {ev}");
    }

    // 5. `history` and `rows` return it whole; the request holds none of it
    // (every page: the newest first, then back with `before`)
    let mut all: Vec<Value> = Vec::new();
    let mut args = json!({"type": "history"});
    loop {
        let h = ask(&kernel, &agent, args.clone()).await;
        let mut page = h["rows"].as_array().cloned().unwrap_or_default();
        page.extend(all);
        all = page;
        match h["next"].as_i64() {
            Some(n) => args = json!({"type": "history", "before": n}),
            None => break,
        }
    }
    let digests: Vec<&Value> = all.iter().filter(|d| d["role"] == "assistant").collect();
    for (d, a) in digests.iter().zip(&answers) {
        assert_eq!(d["attributes"], a["attributes"]);
    }
    for i in 0..6 {
        let body = Value::Array(s.request_messages(i)).to_string();
        for key in ["attributes", "totals", "m-one", "digest"] {
            assert!(!body.contains(key), "request {i} holds {key}");
        }
        // The tree primer names the provider agent, so the bare id `prov_a` may
        // appear; only the ATTRIBUTES carry it as a value of `provider`, and
        // only they carry the usage and cost keys or their exact serialization.
        for frag in [
            "\"provider\":\"prov_a\"",
            "\"used\":{",
            "\"window\":{",
            "\"cost\"",
            "\"model\":",
        ] {
            assert!(
                !body.contains(frag),
                "request {i} holds the attribute fragment {frag}"
            );
        }
        for a in &answers {
            let ser = a["attributes"].to_string();
            assert!(!body.contains(&ser), "request {i} holds a row's attributes");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_and_a_compaction_each_start_a_checkpoint_and_the_totals_go_on() {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_kernel(&tmp, "ra_ckpt").await;
    let _s = script(&agent, passes(5), Duration::ZERO);
    let state = crate::state::state_for(&kernel, &agent);
    let full_of = |r: &Value| r["attributes"]["parts"]["full"] == json!(true);
    say(&kernel, &agent, "one").await;
    say(&kernel, &agent, "two").await;
    let before = rows(&kernel, &agent).await;
    let answers: Vec<&Value> = before.iter().filter(|r| r["role"] == "assistant").collect();
    assert!(full_of(answers[0]) && !full_of(answers[1]));

    // A RESTART: the chat holds nothing of its previous request in RAM
    *state.prev_request.lock().unwrap() = None;
    say(&kernel, &agent, "three").await;
    let third = last_answer(&kernel, &agent).await;
    assert!(full_of(&third), "{third}");
    assert_eq!(
        third["attributes"]["totals"]["requests"], 3,
        "the count goes on after a restart"
    );
    say(&kernel, &agent, "four").await;
    assert!(!full_of(&last_answer(&kernel, &agent).await));

    // A COMPACTION (the projection that fires on a fat view) clears it too
    let provider: Arc<dyn Provider> = Arc::new(SummaryProvider("SUMMARY"));
    let mut fat = vec![role_msg("system", "sys")];
    fat.extend(body(60, 8000));
    fantastic_kernel::test_support::as_agent(
        agent.clone(),
        crate::projection::projected(
            crate::model_format::pass::Pass::for_test(Arc::clone(&provider)),
            &agent,
            &state,
            &kernel,
            "probe",
            "mock_backend",
            crate::constants::DEFAULT_CONTEXT_WINDOW,
            fat,
            4,
        ),
    )
    .await
    .expect("the projection fires");
    assert!(state.prev_request.lock().unwrap().is_none());
    say(&kernel, &agent, "five").await;
    let fifth = last_answer(&kernel, &agent).await;
    assert!(full_of(&fifth), "{fifth}");
    assert_eq!(fifth["attributes"]["totals"]["requests"], 5);
}

/// #970: the chat's running cost goes on after a restart, read from the newest row.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_running_cost_continues_after_a_restart() {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_kernel(&tmp, "ra_cost_restart").await;
    provider_agent(
        &kernel,
        "prov_r",
        json!({"m-r": {"input": 2.0, "output": 10.0}}),
    )
    .await;
    let r = ask(
        &kernel,
        &AgentId::from("kernel_state"),
        json!({"type": "update_agent", "id": agent.as_str(), "provider_id": "prov_r"}),
    )
    .await;
    assert!(r.get("error").is_none(), "{r}");
    never_ask_again(&kernel, &agent).await;
    let s = script(&agent, passes(3), Duration::ZERO);
    *s.report.lock().unwrap() = pass_of("prov_r", "m-r", 1000, 100, None, None).report;
    *s.model.lock().unwrap() = "m-r".to_string();
    let state = crate::state::state_for(&kernel, &agent);
    say(&kernel, &agent, "one").await;
    say(&kernel, &agent, "two").await;
    // A RESTART: the chat holds no running totals in RAM
    *state.cost_running.lock().unwrap() = None;
    *state.used_running.lock().unwrap() = None;
    say(&kernel, &agent, "three").await;
    let third = last_answer(&kernel, &agent).await;
    let one = (1000.0 * 2.0 + 100.0 * 10.0) / 1e6;
    let running = &third["attributes"]["cost"]["running"];
    assert!(
        (running["usd"].as_f64().unwrap() - 3.0 * one).abs() < 1e-12,
        "{third}"
    );
    assert_eq!(running["priced_passes"], json!(3), "{running}");
}

/// The chat's OWN model asking `rows` or `history` on its own chat gets only the visible
/// attributes (#652); a person and another agent get them whole.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_chats_own_reads_carry_only_the_visible_attributes() {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_kernel(&tmp, "ra_own_read").await;
    script(&agent, passes(1), Duration::ZERO);
    say(&kernel, &agent, "go").await;
    let by = |who: AgentId, payload: Value| {
        let (k, a) = (Arc::clone(&kernel), agent.clone());
        async move {
            crate::tests::settled(
                &k,
                fantastic_kernel::test_support::as_agent(
                    who,
                    fantastic_kernel::test_support::send_settled(&k, vec![Item::new(a, payload)]),
                ),
            )
            .await
            .remove(0)
            .result
        }
    };
    let other = AgentId::from("kernel_state");
    for verb in ["rows", "history"] {
        let own = by(agent.clone(), json!({"type": verb})).await;
        let whole = by(other.clone(), json!({"type": verb})).await;
        let person = ask(&kernel, &agent, json!({"type": verb})).await;
        assert_eq!(
            whole, person,
            "{verb}: another agent reads what a person reads"
        );
        let (own, whole) = (
            own["rows"].as_array().unwrap(),
            whole["rows"].as_array().unwrap(),
        );
        assert_eq!(own.len(), whole.len(), "{verb}");
        for r in own {
            let keys: Vec<&String> = r["attributes"]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(k, _)| k)
                .collect();
            assert!(
                keys.iter()
                    .all(|k| crate::row_attrs::VISIBLE.contains(&k.as_str())),
                "{verb}: {r}"
            );
        }
        assert!(
            own.iter().all(|r| r["attributes"]["ts"].is_number()),
            "{verb}: {own:?}"
        );
        assert!(
            whole.iter().any(|r| r["attributes"]["source"].is_string()),
            "{verb}: {whole:?}"
        );
    }
}
