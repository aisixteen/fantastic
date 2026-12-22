//! MAP ONCE: the one mechanism from stored rows to the model's view. The assembly selects
//! pieces with facts and writes no model text; the map writes every model-visible text
//! from the type's declaration ([`super::Decl`]).

use crate::grammar::Grammar;
use std::sync::Arc;

use fantastic_kernel::test_support::as_agent;
use fantastic_kernel::{AgentId, Kernel};
use serde_json::{json, Value};
use tempfile::TempDir;

use super::map::{canonical, message, messages, pieces_of, row, FoldKind, ImageForm, Piece, Shown};
use super::{of, Decl, Section, DEFAULT};

/// Every declared dialect's declaration.
fn registry() -> Vec<&'static Decl> {
    crate::dialect::ids().into_iter().map(of).collect()
}
use crate::tests::{mk_kernel, opens_with_a_time};

/// 2026-11-19 19:40:00 UTC.
const T1: i64 = 1_795_117_200;
/// 2026-11-24 19:40:00 UTC.
const T2: i64 = T1 + 5 * 86_400;

/// `rows` saved through the chat's append.
async fn save(kernel: &Arc<Kernel>, agent: &AgentId, rows: &[Value]) -> Vec<i64> {
    as_agent(
        agent.clone(),
        crate::memory::save_history(agent, kernel, rows),
    )
    .await
    .expect("rows saved")
}

/// The next pass's messages in flight, as the assembly builds them: the arriving message
/// `next`, stamped `stamp`, is stored first, as an arrival is (#795).
async fn assembled(
    kernel: &Arc<Kernel>,
    agent: &AgentId,
    stamp: &crate::row_attrs::Stamp,
) -> Vec<Value> {
    let mut row = json!({"role": "user", "content": "next", "id": kernel.mint_id()});
    stamp.apply(&mut row);
    save(kernel, agent, &[row]).await;
    let state = crate::state::state_for(kernel, agent);
    as_agent(
        agent.clone(),
        crate::assembly::assemble_messages(
            agent,
            &state,
            kernel,
            "c",
            crate::caching::Caching::ProviderCache,
        ),
    )
    .await
    .expect("assemble")
    .0
}

/// A stamp at `ts`, UTC.
fn stamp_at(ts: i64) -> crate::row_attrs::Stamp {
    crate::row_attrs::Stamp {
        ts: json!(ts),
        offset: Some(json!(0)),
    }
}

/// A row with thinking.
fn thinking(content: &str, chars: usize) -> Value {
    json!({"role": "assistant", "content": content, "thinking": "t".repeat(chars)})
}

/// The text of a mapped message.
fn text(m: &Value) -> &str {
    m["content"].as_str().unwrap_or("")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_assistant_message_is_its_stored_text_only() {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_kernel(&tmp, "map_own_text").await;
    let big = format!(
        "[reply to 3 · notes read]\nhead\n{}",
        "x".repeat(crate::constants::AUTOFOLD_AT * 4 + 40)
    );
    let mut answer = thinking("I read it.", 400);
    answer["attributes"] = json!({"ts": T1, "utc_offset": 7200, "keep": {"3": "the gist"}});
    save(
        &kernel,
        &agent,
        &[
            json!({"role": "user", "content": "go", "attributes": {"ts": T1}}),
            answer,
            json!({"role": "user", "content": big}),
            thinking("done", 40),
        ],
    )
    .await;
    let inflight = assembled(&kernel, &agent, &stamp_at(T2)).await;
    for decl in registry() {
        let sent = messages(decl, agent.as_str(), &inflight);
        let mine: Vec<&str> = sent
            .iter()
            .filter(|m| m["role"] == "assistant")
            .map(text)
            .collect();
        assert_eq!(
            mine,
            [
                decl.dialect.render_text("I read it.").expect("renders"),
                decl.dialect.render_text("done").expect("renders")
            ],
            "{}: the model's own text, nothing else",
            decl.name()
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_message_opens_with_a_time_head() {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_kernel(&tmp, "map_no_time").await;
    save(
        &kernel,
        &agent,
        &[
            json!({"role": "user", "content": "with an offset", "attributes": {"ts": T1, "utc_offset": 7200}}),
            json!({"role": "assistant", "content": "ok", "attributes": {"ts": T1, "utc_offset": -18_000}}),
        ],
    )
    .await;
    // a row stored before offsets were: no `utc_offset`
    as_agent(
        agent.clone(),
        crate::memory::store_call(
            &agent,
            &kernel,
            json!({"type": "append", "rows": [
                {"id": kernel.mint_id(), "role": "user", "content": "without one", "attributes": {"ts": T1}},
                {"id": kernel.mint_id(), "role": "assistant", "content": "fine", "attributes": {"ts": T1}},
            ]}),
        ),
    )
    .await
    .expect("appended");
    crate::memory::forget_head(&agent, &kernel);
    let inflight = assembled(&kernel, &agent, &crate::row_attrs::Stamp::now()).await;
    for decl in registry() {
        let sent = messages(decl, agent.as_str(), &inflight);
        assert_eq!(sent.len(), 6, "{sent:?}");
        for m in &sent {
            assert!(!opens_with_a_time(text(m)), "{}: {m}", decl.name());
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_thought_marker_sits_on_the_next_user_side_message() {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_kernel(&tmp, "map_thought").await;
    let ids = save(
        &kernel,
        &agent,
        &[
            json!({"role": "user", "content": "u1"}),
            thinking("a1", 400),
            json!({"role": "user", "content": "u2"}),
            json!({"role": "assistant", "content": "a2"}),
        ],
    )
    .await;
    let inflight = assembled(&kernel, &agent, &crate::row_attrs::Stamp::now()).await;
    let u2 = &inflight[3];
    assert_eq!(
        pieces_of(u2),
        vec![
            Piece::Thought {
                tokens: 100,
                id: ids[1]
            },
            Piece::text("u2")
        ]
    );
    assert_eq!(pieces_of(&inflight[2]), vec![Piece::text("a1")]);
    // the arriving message carries none: the answer before it had no thinking
    assert_eq!(
        pieces_of(inflight.last().unwrap()),
        vec![Piece::text("next")]
    );
    for decl in registry() {
        let sent = messages(decl, agent.as_str(), &inflight);
        let thought = row(
            decl,
            agent.as_str(),
            &[Piece::Thought {
                tokens: 100,
                id: ids[1],
            }],
        );
        assert_eq!(
            text(&sent[3]),
            format!("{thought}\n\nu2"),
            "{}",
            decl.name()
        );
        assert_eq!(text(&sent[2]), "a1", "{}", decl.name());
    }

    // the newest answer thought: the arriving message is the next user-side one
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_kernel(&tmp, "map_thought_last").await;
    let ids = save(
        &kernel,
        &agent,
        &[json!({"role": "user", "content": "u1"}), thinking("a1", 8)],
    )
    .await;
    let inflight = assembled(&kernel, &agent, &crate::row_attrs::Stamp::now()).await;
    assert_eq!(
        pieces_of(inflight.last().unwrap()),
        vec![
            Piece::Thought {
                tokens: 2,
                id: ids[1]
            },
            Piece::text("next")
        ]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_assistant_rows_in_a_row_stack_their_markers() {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_kernel(&tmp, "map_stack").await;
    let ids = save(
        &kernel,
        &agent,
        &[
            json!({"role": "user", "content": "u1"}),
            thinking("a1", 40),
            thinking("a2", 80),
            json!({"role": "user", "content": "u2"}),
            json!({"role": "assistant", "content": "a3"}),
        ],
    )
    .await;
    let inflight = assembled(&kernel, &agent, &crate::row_attrs::Stamp::now()).await;
    assert_eq!(
        pieces_of(&inflight[4]),
        vec![
            Piece::Thought {
                tokens: 10,
                id: ids[1]
            },
            Piece::Thought {
                tokens: 20,
                id: ids[2]
            },
            Piece::text("u2"),
        ]
    );
}

/// One piece of every kind that stands for something not shown whole, for row `id`.
fn markers(id: i64) -> Vec<(&'static str, Piece)> {
    let tag = format!("[reply to {} · notes read]", id + 1);
    vec![
        (
            "folded_reply",
            Piece::Folded {
                kind: FoldKind::Reply,
                agent: "notes".into(),
                verb: "read".into(),
                tokens: 5003,
                id,
                tag_line: tag.clone(),
                head: "first \"line\" <of> it".into(),
                kept: None,
                what: String::new(),
            },
        ),
        (
            "folded_reply_kept",
            Piece::Folded {
                kind: FoldKind::Reply,
                agent: "notes".into(),
                verb: "read".into(),
                tokens: 5003,
                id,
                tag_line: tag.clone(),
                head: "first line".into(),
                kept: Some("the part I need".into()),
                what: String::new(),
            },
        ),
        (
            "folded_recall",
            Piece::Folded {
                kind: FoldKind::Recall,
                agent: "ai".into(),
                verb: "recall".into(),
                tokens: 5003,
                id,
                tag_line: tag.clone(),
                head: String::new(),
                kept: None,
                what: "query \"codename\"".into(),
            },
        ),
        (
            "folded_recall_kept",
            Piece::Folded {
                kind: FoldKind::Recall,
                agent: "ai".into(),
                verb: "recall".into(),
                tokens: 5003,
                id,
                tag_line: format!("[reply to {} · ai recall]", id + 1),
                head: String::new(),
                kept: Some("the gist".into()),
                what: "query \"codename\"".into(),
            },
        ),
        ("thought", Piece::Thought { tokens: 5003, id }),
        (
            "stub",
            Piece::Stub {
                tag_line: tag,
                bytes: 5003,
                id,
            },
        ),
        (
            "image_anchor",
            Piece::Image {
                form: ImageForm::Anchor,
                id: Some(id),
                name: "pic.png".into(),
                width: 64,
                height: 48,
                media_type: "image/png".into(),
                tokens: 5003,
            },
        ),
    ]
}

/// The unfold call a marker written by `decl` holds, read by the dialect's parser, as the
/// stored call text (our form) it gives on.
fn unfold_call(decl: &Decl, marker: &str) -> String {
    let (_, calls) = crate::dialect::written::read_in(decl.dialect, marker).unwrap_or_else(|e| {
        panic!(
            "{}: the unfold call is refused: {e} in {marker}",
            decl.name()
        )
    });
    assert_eq!(calls.len(), 1, "{}: one call in {marker}", decl.name());
    crate::dialect::render_one(Grammar::shipped(), &calls[0])
}

#[test]
fn every_marker_names_its_id_and_the_recall_call() {
    let id = 4242;
    for decl in registry() {
        for (kind, p) in markers(id) {
            let m = row(decl, "ai", std::slice::from_ref(&p));
            assert!(m.contains("4242"), "{} {kind}: no id: {m}", decl.name());
            assert!(m.contains("5003"), "{} {kind}: no size: {m}", decl.name());
            if kind.starts_with("folded_recall") {
                assert!(
                    m.contains("codename"),
                    "{} {kind}: what it recalled: {m}",
                    decl.name()
                );
            }
            if let Piece::Folded { kept: Some(k), .. } = &p {
                assert!(
                    m.contains(k.as_str()),
                    "{} {kind}: the kept summary: {m}",
                    decl.name()
                );
            }
            let call = unfold_call(decl, &m);
            let parsed = crate::tool_parse::calls_of(Grammar::shipped(), &call);
            assert_eq!(parsed.len(), 1, "{} {kind}: {call}", decl.name());
            let a = &parsed[0].arguments;
            assert_eq!(
                a["target_id"],
                json!("ai"),
                "{} {kind}: to the chat itself",
                decl.name()
            );
            assert_eq!(
                a["payload"]["type"],
                json!("recall"),
                "{} {kind}",
                decl.name()
            );
            assert_eq!(
                a["payload"]["id"].to_string().trim_matches('"'),
                id.to_string(),
                "{} {kind}: {call}",
                decl.name()
            );
        }
        // an image the model cannot be shown names it and says so: a recall brings it no
        // closer, so the marker holds no call
        let alt = row(
            decl,
            "ai",
            &[Piece::Image {
                form: ImageForm::Alt,
                id: None,
                name: "pic.png".into(),
                width: 64,
                height: 48,
                media_type: "image/png".into(),
                tokens: 4,
            }],
        );
        assert!(
            alt.contains("pic.png") && alt.contains("not shown to this model"),
            "{alt}"
        );
    }
}

#[test]
fn a_folded_reply_keeps_the_tag_line_and_the_kept_summary() {
    let tag = "[reply to 12 · notes read · \"the plan\"]";
    let kept = Piece::Folded {
        kind: FoldKind::Reply,
        agent: "notes".into(),
        verb: "read".into(),
        tokens: 900,
        id: 40,
        tag_line: tag.into(),
        head: "first line".into(),
        kept: Some("three steps; step 2 is the long one".into()),
        what: String::new(),
    };
    for decl in registry() {
        let m = row(decl, "ai", std::slice::from_ref(&kept));
        assert!(m.starts_with(&format!("{tag}\n")), "{}: {m}", decl.name());
        assert!(
            m.contains("three steps; step 2 is the long one"),
            "{}: {m}",
            decl.name()
        );
        // the block's marker is in the reply form
        assert!(m.contains("\n<folded id=\"40\""), "{}: {m}", decl.name());
    }
}

#[test]
fn map_is_pure() {
    let a = json!({"id": 7, "role": "user", "content": "[reply to 1 · notes read]\nbody",
                   "attributes": {"ts": T1, "utc_offset": 7200, "source": "lead"},
                   "pieces": [{"thought": {"tokens": 3, "id": 6}},
                              {"text": {"text": "[reply to 1 · notes read]\nbody"}}]});
    // the same message, every map's keys in another order
    let b: Value = serde_json::from_str(
        r#"{"pieces": [{"thought": {"id": 6, "tokens": 3}},
                       {"text": {"text": "[reply to 1 · notes read]\nbody"}}],
            "attributes": {"source": "lead", "utc_offset": 7200, "ts": 1795117200},
            "content": "[reply to 1 · notes read]\nbody", "role": "user", "id": 7}"#,
    )
    .unwrap();
    assert_eq!(canonical(&Shown::of(&a)), canonical(&Shown::of(&b)));
    for decl in registry() {
        let once = message(decl, "ai", &Shown::of(&a));
        assert_eq!(
            message(decl, "ai", &Shown::of(&a)),
            once,
            "{}: twice",
            decl.name()
        );
        assert_eq!(
            message(decl, "ai", &Shown::of(&b)),
            once,
            "{}: key order",
            decl.name()
        );
    }
}

/// The environment section of a block mapped by the default type.
fn env_line(block: &str) -> &str {
    block
        .lines()
        .find(|l| l.starts_with("This thread began on "))
        .unwrap_or_else(|| panic!("no environment section: {block}"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_env_block_reads_the_first_row_of_the_thread() {
    let decl = of(DEFAULT);
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_kernel(&tmp, "map_env").await;
    let block = |m: &[Value]| text(&message(decl, agent.as_str(), &Shown::of(&m[0]))).to_string();
    // an empty store: the arriving message is the thread's first row
    {
        let (kernel, agent) = mk_kernel(&tmp, "map_env_first").await;
        let first = assembled(&kernel, &agent, &stamp_at(T1)).await;
        let block = text(&message(decl, agent.as_str(), &Shown::of(&first[0]))).to_string();
        assert!(
            env_line(&block).contains("2026-11-19 (UTC+00:00)"),
            "{block}"
        );
    }
    // rows stored: the first row's date, not the arriving message's
    save(
        &kernel,
        &agent,
        &[
            json!({"role": "user", "content": "u1", "attributes": {"ts": T1, "utc_offset": 7200}}),
            json!({"role": "assistant", "content": "a1", "attributes": {"ts": T2}}),
        ],
    )
    .await;
    let later = assembled(&kernel, &agent, &stamp_at(T2 + 86_400)).await;
    assert!(
        env_line(&block(&later)).contains("2026-11-19 (UTC+02:00)"),
        "{}",
        block(&later)
    );
    // a clear starts a new thread: its row dates it
    save(
        &kernel,
        &agent,
        &[
            json!({"role": "user", "kind": "clear", "refs": [], "title": "cleared",
                 "content": "[cleared 9 · 2 rows] — a new thread",
                 "attributes": {"ts": T2, "utc_offset": 0}}),
        ],
    )
    .await;
    // the block is fixed for a run (#868): the clear's date shows after a restart
    crate::state::drop_state(&kernel, &agent);
    let cleared = assembled(&kernel, &agent, &stamp_at(T2 + 2 * 86_400)).await;
    assert!(
        env_line(&block(&cleared)).contains("2026-11-24 (UTC+00:00)"),
        "{}",
        block(&cleared)
    );
}

#[test]
fn every_section_and_marker_is_a_resource_text() {
    for s in Section::ALL {
        assert!(!super::texts::texts(s).trim().is_empty(), "{s:?}");
    }
    for (kind, t) in super::texts::MARKERS.all() {
        assert!(!t.trim().is_empty(), "{kind}");
    }
}

/// A text that shows a call is one text in our form, written per dialect by the map.
#[test]
fn every_dialect_writes_the_sections_that_show_a_call_in_its_own_form() {
    for decl in registry() {
        for s in Section::ALL {
            let t = super::texts::texts(s);
            let shown = decl.dialect.render_text(t).expect("renders");
            if super::shared_text(s).is_some() {
                assert_eq!(
                    shown,
                    t,
                    "{} {s:?}: a shared text is one text for every dialect",
                    decl.name()
                );
            }
            if decl.name() != DEFAULT && t.contains("{\"name\"") {
                for f in crate::dialect::scan(Grammar::shipped(), t) {
                    if let crate::dialect::Body::Call(c) = f.body {
                        let ours = crate::dialect::render_one(Grammar::shipped(), &c);
                        // a form may hold our object whole inside its own marks
                        let theirs = decl
                            .dialect
                            .write(crate::dialect::Say::Calls(&[c]))
                            .expect("writes");
                        assert_ne!(theirs, ours, "{} {s:?}", decl.name());
                        assert!(
                            !shown.replace(&theirs, "").contains(&ours),
                            "{} {s:?}: a call of ours is left in {shown}",
                            decl.name()
                        );
                    }
                }
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_first_row_with_no_ts_shows_no_date_never_the_clocks() {
    let tmp = TempDir::new().unwrap();
    let (kernel, agent) = mk_kernel(&tmp, "map_env_none").await;
    // an old row, appended as it was: no `ts`
    as_agent(
        agent.clone(),
        crate::memory::store_call(
            &agent,
            &kernel,
            json!({"type": "append", "rows": [
                {"id": kernel.mint_id(), "role": "user", "content": "old"},
            ]}),
        ),
    )
    .await
    .expect("appended");
    crate::memory::forget_head(&agent, &kernel);
    for at in [T1, T2] {
        let m = assembled(&kernel, &agent, &stamp_at(at)).await;
        let block = text(&message(of(DEFAULT), agent.as_str(), &Shown::of(&m[0]))).to_string();
        assert!(!block.contains("This thread began on "), "{block}");
    }
}

/// ONE CALL FORM PER CONTEXT (owner, 2026-12-03): a mapped context holding a call of ours,
/// or an unmapped one whose own rows hold a native block, is a fault; clean ones pass.
#[test]
fn a_context_never_mixes_call_forms() {
    use serde_json::json;
    let done = "{\"name\":\"done\",\"arguments\":{}}";
    let qwen = super::of("qwen3");
    let native = qwen
        .dialect
        .render_text(&format!("ok\n{done}"))
        .expect("renders");
    let clean = [
        json!({"role": "system", "content": "SYS"}),
        json!({"role": "assistant", "content": native}),
    ];
    assert_eq!(super::pass::mixed_forms(qwen, &clean, &[]), None);
    let mixed = [json!({"role": "assistant", "content": format!("ok\n{done}")})];
    assert!(
        super::pass::mixed_forms(qwen, &mixed, &[]).is_some(),
        "our form in a mapped context"
    );
    let quoted = [json!({"role": "assistant", "content": format!("like `{done}`")})];
    assert_eq!(
        super::pass::mixed_forms(qwen, &quoted, &[]),
        None,
        "a call in code is a mention"
    );
    let ours = super::of(DEFAULT);
    assert_eq!(
        super::pass::mixed_forms(
            ours,
            &[json!({"role": "assistant", "content": format!("ok\n{done}")})],
            &[]
        ),
        None
    );
    let foreign = [
        json!({"role": "assistant", "content": crate::dialect::written::done(crate::dialect::written::NATIVE_ID)}),
    ];
    assert!(
        super::pass::mixed_forms(ours, &foreign, &[]).is_some(),
        "a native block in an unmapped context"
    );
}

/// ONE FORM, EVERY DIALECT: a history rendered for any declared dialect never trips the
/// one-form check (every row's calls, a user row's included, are its own form).
#[test]
fn every_dialect_context_holds_one_call_form() {
    use serde_json::json;
    let calls = [
        "{\"name\":\"send\",\"arguments\":{\"routing\":{\"target_id\":\"notes\"},\"payload\":{\"type\":\"read\",\"path\":\"a.md\"}}}",
        "{\"name\":\"done\",\"arguments\":{}}",
        "{\"name\":\"stop\",\"arguments\":{\"reason\":\"x <y> & z\"}}",
    ];
    for id in crate::dialect::ids() {
        let decl = super::of(id);
        let rows: Vec<serde_json::Value> = calls
            .iter()
            .flat_map(|c| {
                [
                    json!({"role": "user", "content": format!("please, like {c}"), "attributes": {"source": "ai"}}),
                    json!({"role": "assistant", "content": format!("ok\n{c}")}),
                ]
            })
            .collect();
        let (sent, fault) = super::map::capture(|| super::map::messages(decl, "ai", &rows));
        assert_eq!(fault, None, "{id}");
        assert_eq!(
            super::pass::mixed_forms(decl, &sent, &[]),
            None,
            "{id}: {sent:?}"
        );
    }
}

/// ONLY THE CHAT'S OWN TEXT IS REWRITTEN (owner, #1243): a person's row on a native format
/// reaches the provider byte for byte, a row the chat wrote is in the model's form, and
/// `mixed_forms` does not read the person's row.
#[test]
fn a_persons_row_is_plain_text_on_a_native_format() {
    use serde_json::json;
    let done = "{\"name\":\"done\",\"arguments\":{}}";
    let qwen = super::of("qwen3");
    let person = json!({"role": "user", "content": done, "attributes": {"source": "client-1"}});
    let own = json!({"role": "user", "content": done, "attributes": {"source": "ai"}});
    let sent = super::map::messages(qwen, "ai", &[person.clone(), own.clone()]);
    assert_eq!(
        sent[0]["content"], done,
        "the person's row is sent byte for byte"
    );
    assert_eq!(
        sent[1]["content"],
        qwen.dialect.render_text(done).expect("renders")
    );
    assert_ne!(sent[1]["content"], done);
    // the row has no source at all: nobody the chat wrote it for
    let bare = super::map::messages(qwen, "ai", &[json!({"role": "user", "content": done})]);
    assert_eq!(bare[0]["content"], done);
    // a record the chat wrote itself (a notice) is rendered whatever its source
    let notice = json!({"role": "user", "kind": "notice", "content": done, "attributes": {"source": "client-1"}});
    assert_ne!(
        super::map::messages(qwen, "ai", &[notice])[0]["content"],
        done
    );
    // mixed_forms skips the person's row and still reads the chat's own
    let unread = [true, false];
    let rows = [
        json!({"role": "user", "content": done}),
        json!({"role": "user", "content": "plain"}),
    ];
    assert_eq!(
        super::pass::mixed_forms(qwen, &rows, &unread),
        None,
        "the person's call-shaped block is plain text"
    );
    assert!(
        super::pass::mixed_forms(qwen, &rows, &[false, false]).is_some(),
        "a row read for a form is still checked"
    );
}
