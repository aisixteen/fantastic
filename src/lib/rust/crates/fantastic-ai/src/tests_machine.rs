//! THE CONTEXT STATE MACHINE (#868), PR1: the byte-for-byte property, over a chat driven
//! through scripted passes (no model, the crate's scripted provider).
//!
//! The property: between planned transitions (compaction, clear, a restart with a changed
//! record or system prompt) every request of a chat extends the previous request byte for
//! byte: the messages of request k are the first messages of request k+1, each equal as JSON
//! (the provider's `cache_mark` flag aside: it moves by design and never changes the bytes).
//!
//! A scenario that fails on today's main is `#[ignore = "#868: <case>"]` with the exact
//! case; each is the work item of a later PR, which removes the `ignore`.

use super::*;
use crate::constants::AUTOFOLD_AT;
use std::sync::atomic::{AtomicUsize, Ordering};

const DONE: &str = "finished";
const RECALL_TASK: &str = "You are rebuilding your own working context";
/// How the ask for a compaction's summary opens, `compact`'s and `fold`'s.
const SUMMARY_ASK: &str = "Write a summary of a part of our conversation";

// ─── the harness ────────────────────────────────────────────────────────────

/// A request without the provider's cache flag.
fn bare(msgs: &[Value]) -> Vec<Value> {
    msgs.iter()
        .map(|m| {
            let mut m = m.clone();
            if let Some(o) = m.as_object_mut() {
                o.remove("cache_mark");
            }
            m
        })
        .collect()
}

fn text_of(m: &Value) -> &str {
    m["content"].as_str().unwrap_or("")
}

/// A task request (a summary, a recall's choice), not a chat request: the chat's own
/// requests are the ones the property is about.
fn is_task(msgs: &[Value]) -> bool {
    let first = msgs.first().map_or("", text_of);
    // a large reply's summary, asked before its first send
    first.starts_with("Summarize the conversation excerpt")
        // a compaction's summary is asked at the end of the chat's own request (#1401, #1319)
        || msgs.iter().any(|m| text_of(m).starts_with(SUMMARY_ASK))
        || msgs
            .last()
            .map_or("", text_of)
            .trim_start()
            .starts_with(RECALL_TASK)
}

/// What the chat's provider was handed for its own passes, in order.
fn chat_requests(s: &MockScript) -> Vec<Vec<Value>> {
    s.requests
        .lock()
        .unwrap()
        .iter()
        .filter(|m| !is_task(m))
        .map(|m| bare(m))
        .collect()
}

/// `None` when `prev` is a prefix of `next`; else where it is not: the message, its role,
/// the first differing byte of its JSON and a few bytes either side.
fn first_difference(prev: &[Value], next: &[Value]) -> Option<String> {
    for (i, p) in prev.iter().enumerate() {
        let Some(n) = next.get(i) else {
            return Some(format!(
                "message {i} ({}) is gone: the next request holds {} messages",
                p["role"],
                next.len()
            ));
        };
        if n == p {
            continue;
        }
        let (a, b) = (
            serde_json::to_string(p).unwrap(),
            serde_json::to_string(n).unwrap(),
        );
        let at = a.bytes().zip(b.bytes()).take_while(|(x, y)| x == y).count();
        let snip = |s: &str| -> String {
            let from = (0..=at.saturating_sub(40))
                .rev()
                .find(|k| s.is_char_boundary(*k))
                .unwrap_or(0);
            let to = (at + 60..=s.len())
                .find(|k| s.is_char_boundary(*k))
                .unwrap_or(s.len());
            s[from..to].to_string()
        };
        return Some(format!(
            "message {i} ({}) differs at byte {at} of its JSON: was `{}` now `{}` [row opens `{}`]",
            p["role"],
            snip(&a),
            snip(&b),
            text_of(p)
                .chars()
                .take(50)
                .collect::<String>()
                .replace('\n', "\\n"),
        ));
    }
    None
}

/// Every place a request of the chat does not extend the one before it: `(k, what)` for
/// request `k` against `k - 1`.
fn breaks(reqs: &[Vec<Value>]) -> Vec<(usize, String)> {
    (1..reqs.len())
        .filter_map(|k| first_difference(&reqs[k - 1], &reqs[k]).map(|d| (k, d)))
        .collect()
}

/// The property, with no planned transition: no request breaks, from request `from` on.
fn assert_append_only(s: &MockScript, from: usize) -> Vec<Vec<Value>> {
    let reqs = chat_requests(s);
    let broken: Vec<_> = breaks(&reqs)
        .into_iter()
        .filter(|(k, _)| *k >= from)
        .collect();
    assert!(
        broken.is_empty(),
        "of {} chat requests, these do not extend the one before: {broken:#?}",
        reqs.len()
    );
    reqs
}

/// The property where answers were corrected (#1333): each request extends the one before it,
/// but `(k, from)` of `after`: request `k` follows a corrected answer and extends `from`, the
/// last request sent before the wrong one was in it.
fn assert_extends(s: &MockScript, after: &[(usize, usize)]) -> Vec<Vec<Value>> {
    let reqs = chat_requests(s);
    for k in 1..reqs.len() {
        let from = after.iter().find(|(n, _)| *n == k).map_or(k - 1, |a| a.1);
        assert_eq!(
            first_difference(&reqs[from], &reqs[k]),
            None,
            "request {k} of {} extends request {from}",
            reqs.len()
        );
    }
    reqs
}

/// The id of the newest `<folded id="N"` marker in a request.
fn folded_id(msgs: &[Value]) -> Option<i64> {
    msgs.iter().rev().find_map(|m| {
        let t = text_of(m);
        let at = t.rfind("<folded id=\"")? + "<folded id=\"".len();
        t[at..].split('"').next()?.parse().ok()
    })
}

fn recall_of(agent: &AgentId, id: i64) -> String {
    call_envelope(agent.as_str(), json!({"type": "recall", "id": id}), None)
}

/// A reply with a body just over [`AUTOFOLD_AT`] tokens.
fn large_reply(pid: i64) -> String {
    format!(
        "[reply to {pid} · notes read]\nhead line\n{}",
        "x".repeat(AUTOFOLD_AT * 4 + 4)
    )
}

/// The chat's answer to its n-th request, given the request.
type Answer = Box<dyn Fn(usize, &[Value]) -> String + Send + Sync>;

/// The answer to the chat's n-th summary task.
type Summary = Box<dyn Fn(usize) -> String + Send + Sync>;

/// One chat on the scripted provider. Its chat requests are answered by `answer` (with the
/// request's index among the chat's own); a summary task is answered `SUMMARY-<n>`, a
/// recall's choice with no expansion.
struct Rig {
    _tmp: TempDir,
    kernel: Arc<Kernel>,
    agent: AgentId,
    s: Arc<MockScript>,
}

impl Rig {
    async fn new(tag: &str, window: Option<i64>, answer: Answer) -> Rig {
        Rig::summarised(
            tag,
            window,
            answer,
            Box::new(|n| format!("SUMMARY-{}", n + 1)),
        )
        .await
    }

    /// [`Rig::new`] whose summary tasks are answered by `summary` (with the task's index
    /// among the summaries).
    async fn summarised(tag: &str, window: Option<i64>, answer: Answer, summary: Summary) -> Rig {
        let tmp = TempDir::new().unwrap();
        let (kernel, agent) = mk_kernel(&tmp, tag).await;
        let rig = Rig {
            _tmp: tmp,
            kernel,
            agent: agent.clone(),
            s: script(&agent, Vec::new(), Duration::ZERO),
        };
        if let Some(w) = window {
            rig.update(json!({"context_window": w, "output_reserve": 0}))
                .await;
        }
        let chats = AtomicUsize::new(0);
        let sums = AtomicUsize::new(0);
        *rig.s.responder.lock().unwrap() = Some(Box::new(move |msgs: &[Value]| {
            if msgs
                .last()
                .map_or("", text_of)
                .trim_start()
                .starts_with(RECALL_TASK)
            {
                return Some(r#"{"expand": [], "why": "fine"}"#.to_string());
            }
            if is_task(msgs) {
                return Some(summary(sums.fetch_add(1, Ordering::SeqCst)));
            }
            Some(answer(chats.fetch_add(1, Ordering::SeqCst), msgs))
        }));
        rig
    }

    async fn update(&self, fields: Value) {
        let mut p = json!({"type": "update_agent", "id": self.agent.as_str()});
        for (k, v) in fields.as_object().unwrap() {
            p[k] = v.clone();
        }
        let r = self.verb_on(&AgentId::from("kernel_state"), p).await;
        assert!(r.get("error").is_none(), "{r}");
    }

    async fn verb_on(&self, to: &AgentId, payload: Value) -> Value {
        crate::tests::settled(
            &self.kernel,
            fantastic_kernel::test_support::send_settled(
                &self.kernel,
                vec![Item::new(to.clone(), payload)],
            ),
        )
        .await
        .remove(0)
        .result
    }

    async fn verb(&self, payload: Value) -> Value {
        self.verb_on(&self.agent, payload).await
    }

    /// One message to the chat, then wait until every agent is quiet.
    async fn say(&self, text: &str) {
        let r = self
            .verb(json!({"type": "send", "text": text, "client_id": "probe"}))
            .await;
        assert!(r.get("error").is_none(), "{r}");
        assert!(
            crate::tests::settle(&self.kernel).await,
            "the agents never went quiet"
        );
    }

    /// One message the chat wrote itself (a tool reply it delivers to itself), then wait
    /// until every agent is quiet: only such text is read for a `[reply to …]` header (#1243).
    async fn say_as_chat(&self, text: &str) {
        let me = self.agent.clone();
        let r = crate::tests::settled(
            &self.kernel,
            fantastic_kernel::test_support::as_agent(
                me.clone(),
                fantastic_kernel::test_support::send_settled(
                    &self.kernel,
                    vec![Item::new(
                        me,
                        json!({"type": "send", "text": text, "client_id": "probe"}),
                    )],
                ),
            ),
        )
        .await
        .remove(0)
        .result;
        assert!(r.get("error").is_none(), "{r}");
        assert!(
            crate::tests::settle(&self.kernel).await,
            "the agents never went quiet"
        );
    }

    /// A `stop`, answered while a pass still runs.
    async fn stop(&self) -> Value {
        fantastic_kernel::test_support::send_settled(
            &self.kernel,
            vec![Item::new(self.agent.clone(), json!({"type": "stop"}))],
        )
        .await
        .remove(0)
        .result
    }

    async fn rows(&self) -> Vec<Value> {
        self.verb(json!({"type": "rows"})).await["rows"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    }

    fn chats(&self) -> Vec<Vec<Value>> {
        chat_requests(&self.s)
    }
}

fn done(n: usize) -> String {
    format!("Noted {n}.\n{DONE}")
}

fn done_answer() -> Answer {
    Box::new(|n, _| done(n))
}

// ─── the harness itself ─────────────────────────────────────────────────────

#[test]
fn the_check_names_the_message_and_the_first_differing_byte() {
    let a = vec![
        json!({"role": "system", "content": "S"}),
        json!({"role": "user", "content": "one two three"}),
    ];
    let mut b = a.clone();
    b.push(json!({"role": "assistant", "content": "ok"}));
    assert_eq!(first_difference(&a, &b), None, "an append is an extension");
    let mut c = b.clone();
    c[1] = json!({"role": "user", "content": "one TWO three"});
    let d = first_difference(&a, &c).expect("a rewrite is seen");
    assert!(d.starts_with("message 1 (\"user\") differs at byte"), "{d}");
    assert!(
        d.contains("one two three") && d.contains("one TWO three"),
        "{d}"
    );
    assert!(
        first_difference(&b, &a).is_some_and(|d| d.contains("is gone")),
        "a shorter request is a break"
    );
}

// ─── the scenarios that hold on main ────────────────────────────────────────

/// S1 plain turns: three exchanges.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s1_plain_turns_each_request_extends_the_last() {
    let rig = Rig::new("mc_plain", None, done_answer()).await;
    for t in ["one", "two", "three"] {
        rig.say(t).await;
    }
    let reqs = assert_append_only(&rig.s, 1);
    assert_eq!(reqs.len(), 3, "one chat request per turn");
}

/// S2 a large reply folded from its first send, with its summary.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s2_a_large_reply_is_folded_from_its_first_send_and_stays_so() {
    let rig = Rig::new("mc_large", Some(1_000_000), done_answer()).await;
    rig.say("go").await;
    rig.say_as_chat(&large_reply(9)).await;
    rig.say("again").await;
    rig.say("and again").await;
    let reqs = assert_append_only(&rig.s, 1);
    let first = serde_json::to_string(&reqs[1]).unwrap();
    assert!(
        first.contains("SUMMARY-1") && !first.contains(&"x".repeat(1000)),
        "folded in the request that first holds it"
    );
}

/// S3 a recall arrives as a NEW row, whole, and is not refolded; the folded row is untouched.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s3_a_recall_arrives_as_a_new_row_and_is_never_refolded() {
    let agent_id = Arc::new(std::sync::Mutex::new(None::<AgentId>));
    let a2 = Arc::clone(&agent_id);
    let recalled = AtomicUsize::new(0);
    let rig = Rig::new(
        "mc_recall",
        Some(1_000_000),
        Box::new(move |n, msgs| match folded_id(msgs) {
            Some(id) if recalled.fetch_add(1, Ordering::SeqCst) == 0 => {
                recall_of(a2.lock().unwrap().as_ref().unwrap(), id)
            }
            _ => done(n),
        }),
    )
    .await;
    *agent_id.lock().unwrap() = Some(rig.agent.clone());
    rig.say_as_chat(&large_reply(9)).await;
    rig.say("next").await;
    rig.say("and next").await;
    let reqs = assert_append_only(&rig.s, 1);
    let last = serde_json::to_string(reqs.last().unwrap()).unwrap();
    assert!(
        last.contains(&"x".repeat(1000)),
        "the recall reply is whole in the last request"
    );
    assert!(
        last.contains("SUMMARY-1"),
        "and the folded row still carries its summary"
    );
}

/// S4 thinking rows: each answer thinks; the thoughts are markers from the next request on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s4_thinking_rows_stay_as_they_were_sent() {
    let rig = Rig::new(
        "mc_think",
        None,
        Box::new(|n, _| format!("<think>PLAN-{n}</think>Answer {n}.\n{DONE}")),
    )
    .await;
    for t in ["one", "two", "three", "four"] {
        rig.say(t).await;
    }
    let reqs = assert_append_only(&rig.s, 1);
    let last = serde_json::to_string(reqs.last().unwrap()).unwrap();
    assert!(last.contains("<thought id="), "{last}");
    assert!(
        !last.contains("PLAN-0"),
        "a thought never rides in the clear: {last}"
    );
}

/// S5 failed attempts and re-asks: an answer with a broken call is re-asked inside its
/// pass; a pass that gives up leaves its attempts behind, in the next request too, for no right
/// answer followed them.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s5_failed_attempts_and_reasks_are_kept_as_sent() {
    // turn 1: a broken call, re-asked once, then an answer; turn 2: an answer; turn 3:
    // broken calls until the harness gives up; turn 4: an answer
    let give_up = 1 + crate::constants::CALL_RETRIES;
    let rig = Rig::new(
        "mc_attempt",
        None,
        Box::new(move |n, _| {
            if n == 0 || (3..3 + give_up).contains(&n) {
                foreign_call()
            } else {
                done(n)
            }
        }),
    )
    .await;
    for t in ["one", "two", "three", "four"] {
        rig.say(t).await;
    }
    let reqs = assert_extends(&rig.s, &[(2, 0)]);
    let last = reqs.last().unwrap();
    assert!(holds_wrong(last), "not corrected, so still there: {last:?}");
    assert!(
        reqs.len() > 5,
        "re-asks are requests of their own: {}",
        reqs.len()
    );
    assert!(
        rig.rows()
            .await
            .iter()
            .any(|r| r["kind"] == json!("attempt")),
        "attempts are stored rows"
    );
}

/// A call in the form of our `xml` dialect: a block a chat of the default form does not read
/// (#971). Written through the dialect, never spelled out.
fn foreign_call() -> String {
    crate::dialect::written::send(
        crate::dialect::XML_ID,
        "notes",
        json!({"type": "read", "path": "a.md"}),
    )
}
/// The first line of the re-ask a foreign answer gets.
const FOREIGN_NOTE: &str = "this is not your call form: it is not run.";

/// The chat's assistant rows that are no kept attempt.
async fn accepted(rig: &Rig) -> Vec<String> {
    rig.rows()
        .await
        .into_iter()
        .filter(|r| r["role"] == json!("assistant") && r["kind"] != json!("attempt"))
        .map(|r| text_of(&r).to_string())
        .collect()
}

/// S5b foreign answers (#971): an answer of blocks of another form, and one with our `done` next
/// to them, are each kept as an attempt and re-asked; the `done` does not run; the request after
/// a corrected one extends the request before it; the passes after them are not refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s5b_a_foreign_answer_is_an_attempt_and_the_chat_goes_on() {
    // turn 1: invoke only, then a call; turn 2: done + invoke, then a call; turn 3: a call
    let rig = Rig::new(
        "mc_foreign",
        None,
        Box::new(|n, _| match n {
            0 => format!("Sending.\n{}", foreign_call()),
            2 => format!("Reading it.\n{}\n{DONE}", foreign_call()),
            n => done(n),
        }),
    )
    .await;
    for t in ["one", "two", "three"] {
        rig.say(t).await;
    }
    let reqs = assert_extends(&rig.s, &[(2, 0), (4, 2)]);
    assert_eq!(
        reqs.len(),
        5,
        "each foreign answer is re-asked once, its done never ran"
    );
    for k in [1, 3] {
        let note = text_of(reqs[k].last().unwrap());
        assert!(
            note.starts_with("[malformed call — nothing ran] line ") && note.contains(FOREIGN_NOTE),
            "request {k} re-asks with the note: {note}"
        );
        assert!(
            text_of(&reqs[k][reqs[k].len() - 2]).contains(&foreign_call()),
            "request {k} holds the foreign answer as sent"
        );
    }
    let attempts: Vec<Value> = rig
        .rows()
        .await
        .into_iter()
        .filter(|r| r["kind"] == json!("attempt"))
        .collect();
    assert_eq!(
        attempts.len(),
        4,
        "two answers and their re-asks are kept: {attempts:#?}"
    );
    assert!(attempts
        .iter()
        .filter(|r| r["role"] == json!("assistant"))
        .all(|r| text_of(r).contains(&foreign_call())));
    let rows = accepted(&rig).await;
    let opener = crate::grammar::Grammar::shipped().call_open();
    assert!(
        rows.iter().all(|t| !t.contains(opener)),
        "no foreign answer is a plain row: {rows:#?}"
    );
    // the later passes were sent and accepted: nothing refused them
    assert_eq!(rows, [done(1), done(3), done(4)]);
}

/// S5c foreign answers to the end (#971): a chat that keeps answering blocks of another form ends
/// its pass as malformed answers do (the harness's `stop`, attempts kept), and the next
/// pass runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s5c_foreign_answers_to_the_end_stop_the_pass_and_the_next_runs() {
    let give_up = 1 + crate::constants::CALL_RETRIES;
    let rig = Rig::new(
        "mc_foreign_stop",
        None,
        Box::new(move |n, _| {
            if n < give_up {
                format!("Sending.\n{}", foreign_call())
            } else {
                done(n)
            }
        }),
    )
    .await;
    rig.say("one").await;
    rig.say("two").await;
    let reqs = assert_append_only(&rig.s, 1);
    assert_eq!(
        reqs.len(),
        give_up + 1,
        "the model is not asked again after the last attempt"
    );
    let rows = accepted(&rig).await;
    assert_eq!(rows.len(), 2, "{rows:#?}");
    assert!(
        rows[0].contains("{\"name\":\"stop\""),
        "the harness stop: {}",
        rows[0]
    );
    assert_eq!(rows[1], done(give_up), "the next pass is not refused");
}

// ─── corrected answers leave the view (#1333) ───────────────────────────────────────

/// The ids of the stored wrong answers and the notes that asked again.
async fn attempts(rig: &Rig) -> Vec<i64> {
    rig.rows()
        .await
        .iter()
        .filter(|r| r["kind"] == json!("attempt"))
        .filter_map(|r| r["id"].as_i64())
        .collect()
}

/// Whether a request holds a broken call of the script, or a note that asked again.
fn holds_wrong(req: &[Value]) -> bool {
    req.iter()
        .any(|m| text_of(m).contains(&foreign_call()) || text_of(m).starts_with("[malformed call"))
}

/// A chat whose n-th answer is a wrong one where `wrong` says so.
async fn dropping(tag: &str, window: Option<i64>, wrong: fn(usize) -> bool) -> Rig {
    Rig::new(
        tag,
        window,
        Box::new(move |n, _| {
            if wrong(n) {
                format!("Said {n}.\n{}", foreign_call())
            } else {
                done(n)
            }
        }),
    )
    .await
}

/// S5d a corrected answer leaves the view: the next request is the one from BEFORE the wrong
/// answer, byte for byte, and what came after; what it said stands on top of the right answer;
/// the store keeps the rows; a restart sends the same bytes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s5d_a_corrected_answer_leaves_the_view_and_the_request_before_it_is_extended() {
    // turn 1: right; turn 2: wrong, wrong, right; turn 3: wrong, right; turns 4 and 5: right
    let rig = dropping("mc_drop", None, |n| [1, 2, 4].contains(&n)).await;
    for t in ["one", "two", "three", "four"] {
        rig.say(t).await;
    }
    crate::state::drop_state(&rig.kernel, &rig.agent);
    rig.say("five").await;
    let reqs = rig.chats();
    assert_eq!(reqs.len(), 8, "every wrong answer is asked again once");
    // inside a pass each request extends the one before; after it, the pass's FIRST request
    for (k, before) in [(1, 0), (2, 1), (3, 2), (4, 1), (5, 4), (6, 4), (7, 6)] {
        assert_eq!(
            first_difference(&reqs[before], &reqs[k]),
            None,
            "request {k} extends request {before}"
        );
    }
    let wrong: Vec<usize> = (0..reqs.len()).filter(|k| holds_wrong(&reqs[*k])).collect();
    assert_eq!(wrong, [2, 3, 5], "only the re-asks hold a wrong answer");
    let texts: Vec<&str> = reqs[7][1..].iter().map(text_of).collect();
    assert_eq!(
        texts,
        [
            "one",
            &done(0),
            "two",
            &format!("Said 1.\n\nSaid 2.\n\n{}", done(3)),
            "three",
            &format!("Said 4.\n\n{}", done(5)),
            "four",
            &done(6),
            "five"
        ],
        "the conversation reads as if every answer had been right"
    );
    assert_eq!(attempts(&rig).await.len(), 6, "the store keeps them");
}

/// S5e what is not corrected stays: a pass the harness stopped keeps its wrong answers in view,
/// so the next request extends the last one, until the next right answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s5e_wrong_answers_never_corrected_stay_until_the_next_right_one() {
    let rig = dropping("mc_drop_stop", None, |n| {
        n <= crate::constants::CALL_RETRIES
    })
    .await;
    for t in ["one", "two", "three"] {
        rig.say(t).await;
    }
    let reqs = rig.chats();
    let last = crate::constants::CALL_RETRIES;
    assert_eq!(reqs.len(), last + 3, "the harness stopped the first pass");
    assert_eq!(first_difference(&reqs[last], &reqs[last + 1]), None);
    assert!(holds_wrong(&reqs[last + 1]), "nothing corrected them yet");
    assert_eq!(first_difference(&reqs[0], &reqs[last + 2]), None);
    assert!(!holds_wrong(&reqs[last + 2]), "the right answer did");
}

/// The rows the newest stored view lists.
async fn viewed(rig: &Rig) -> Vec<i64> {
    let rows = rig.rows().await;
    let view = rows.iter().rfind(|r| r["kind"] == json!("view"));
    let ids = view.and_then(|v| v["ids"].as_array()).cloned();
    ids.unwrap_or_default()
        .iter()
        .filter_map(|e| e["id"].as_i64())
        .collect()
}

/// Folds the first exchange of the chat, by hand.
async fn fold_first(rig: &Rig) -> Value {
    let rows = rig.rows().await;
    let plain: Vec<&Value> = rows
        .iter()
        .filter(|r| r["kind"].is_null() && r["role"] != json!("system"))
        .collect();
    rig.verb(json!({
        "type": "context_fold", "from": plain[0]["id"], "to": plain[1]["id"], "summary": "THE FOLD"
    }))
    .await
}

/// S5f a view written while a wrong answer was in it still holds once the answer is corrected:
/// it is no stale view, and only the wrong answers leave it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s5f_a_view_that_lists_a_wrong_answer_is_not_stale_once_it_is_corrected() {
    // turn 3 is wrong until the harness stops it; the fold is written before turn 4
    let rig = dropping("mc_drop_view", None, |n| {
        (2..=2 + crate::constants::CALL_RETRIES).contains(&n)
    })
    .await;
    for t in ["one", "two", "three"] {
        rig.say(t).await;
    }
    let r = fold_first(&rig).await;
    assert_eq!(r["rows"], json!(2), "{r}");
    let (wrong, view) = (attempts(&rig).await, viewed(&rig).await);
    assert!(!wrong.is_empty() && wrong.iter().all(|id| view.contains(id)));
    for t in ["four", "five", "six"] {
        rig.say(t).await;
    }
    let reqs = rig.chats();
    let [four, five, six] = &reqs[reqs.len() - 3..] else {
        panic!("three requests after the fold")
    };
    assert!(holds_wrong(four), "not corrected yet");
    assert!(!holds_wrong(five) && !holds_wrong(six), "corrected");
    for r in [four, five, six] {
        assert!(text_of(&r[1]).contains("THE FOLD"), "the view still holds");
        assert!(r.iter().all(|m| text_of(m) != "one"), "nothing unfolded");
    }
    assert_eq!(first_difference(five, six), None);
}

/// S5g a fold and a recall list none of the corrected answers, and the requests after each
/// extend each other.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s5g_a_fold_and_a_recall_leave_the_corrected_answers_out() {
    // turns 1 and 2 are wrong once, then right
    let rig = dropping("mc_drop_fold", None, |n| [0, 2].contains(&n)).await;
    for t in ["one", "two", "three"] {
        rig.say(t).await;
    }
    let wrong = attempts(&rig).await;
    assert_eq!(wrong.len(), 4);
    let r = fold_first(&rig).await;
    assert_eq!(r["rows"], json!(2), "the message and its right answer: {r}");
    let folded = viewed(&rig).await;
    rig.say("four").await;
    rig.say("five").await;
    let r = rig.verb(json!({"type": "context_recall"})).await;
    assert!(r.get("error").is_none(), "{r}");
    let recalled = viewed(&rig).await;
    rig.say("six").await;
    rig.say("seven").await;
    let reqs = rig.chats();
    let last = &reqs[reqs.len() - 4..];
    assert!(last.iter().all(|r| !holds_wrong(r)));
    assert_eq!(first_difference(&last[0], &last[1]), None);
    assert_eq!(first_difference(&last[2], &last[3]), None);
    for view in [folded, recalled] {
        assert!(!view.is_empty(), "a view was written");
        assert!(
            view.iter().all(|id| !wrong.contains(id)),
            "{view:?} {wrong:?}"
        );
    }
}

/// What stays of a wrong answer, case by case: `(rows, the rows of the view)`, a row as its
/// role, its kind and its text.
#[test]
fn a_corrected_answer_leaves_its_words_and_nothing_else() {
    type Row<'a> = (&'a str, &'a str, &'a str);
    const STOP: &str = r#"{"name":"stop","arguments":{"reason":"r"}}"#;
    const OLD_DONE: &str = r#"{"name":"done","arguments":{}}"#;
    let bad = foreign_call();
    let looped = crate::model_format::fill(
        crate::model_format::texts::REPEAT_NOTICE,
        &[("text", "again"), ("seen", "9")],
    );
    let broken = |said: &str| format!("{said}\n{bad}");
    let on_top = |said: &str| format!("{said}\n\n{DONE}");
    let (one, two, fence) = (broken("One."), broken("Two."), "```\ncode");
    let again = on_top("One.");
    // an answer with a call, and the two rows that are no answer: a cut one and a stopped one
    let send = r#"{"name":"send","arguments":{"routing":{"target_id":"notes"},"type":"read"}}"#;
    let cut = format!("[{}]\nhalf a", crate::model_format::texts::CUT_WHY);
    let wrapped = format!("A <b> tag. One.<calls>{bad}");
    let (a, u) = ("assistant", "user");
    let (wrong, note) = ("attempt", "[malformed call]");
    let cases: Vec<(&str, Vec<Row>, Vec<(&str, &str, String)>)> = vec![
        (
            "a broken call goes, the words before it stay on the right answer",
            vec![(a, wrong, &one), (u, wrong, note), (a, "", DONE)],
            vec![(a, "", on_top("One."))],
        ),
        (
            "markup that touches the broken call goes with it, other markup stays",
            vec![(a, wrong, &wrapped), (u, wrong, note), (a, "", DONE)],
            vec![(a, "", on_top("A <b> tag. One."))],
        ),
        (
            "a report with no call is what the answer after it says",
            vec![
                (a, wrong, "The report."),
                (u, wrong, "[no call]"),
                (a, "", DONE),
            ],
            vec![(a, "", on_top("The report."))],
        ),
        (
            "two wrong answers: both are kept, in order",
            vec![
                (a, wrong, &one),
                (u, wrong, note),
                (a, wrong, &two),
                (u, wrong, note),
                (a, "", DONE),
            ],
            vec![(a, "", on_top("One.\n\nTwo."))],
        ),
        (
            "what is said again stands once",
            vec![
                (a, wrong, &one),
                (u, wrong, note),
                (a, wrong, &one),
                (u, wrong, note),
                (a, "", &again),
            ],
            vec![(a, "", on_top("One."))],
        ),
        (
            "an answer that repeated itself leaves nothing",
            vec![
                (a, wrong, "again again"),
                (u, wrong, &looped),
                (a, "", DONE),
            ],
            vec![(a, "", DONE.to_string())],
        ),
        (
            "a broken call with no word leaves nothing",
            vec![(a, wrong, &bad), (u, wrong, note), (a, "", DONE)],
            vec![(a, "", DONE.to_string())],
        ),
        (
            "no answer follows (the pass failed): the words stay where they were",
            vec![
                (a, wrong, &one),
                (u, wrong, note),
                (u, "error", "failed"),
                (u, "", "next"),
                (a, "", DONE),
            ],
            vec![
                (a, wrong, "One.".into()),
                (u, "error", "failed".into()),
                (u, "", "next".into()),
                (a, "", DONE.into()),
            ],
        ),
        (
            "words that would hide the call of the answer stay a row of their own",
            vec![(a, wrong, fence), (u, wrong, note), (a, "", send)],
            vec![(a, wrong, fence.into()), (a, "", send.into())],
        ),
        (
            "a stop corrects nothing",
            vec![
                (a, wrong, &one),
                (u, wrong, note),
                (a, "", STOP),
                (u, "", "next"),
            ],
            vec![
                (a, wrong, one.clone()),
                (u, wrong, note.into()),
                (a, "", STOP.into()),
                (u, "", "next".into()),
            ],
        ),
        (
            "nor does what a stopped pass had said, or a cut answer",
            vec![
                (a, wrong, &one),
                (u, wrong, note),
                (a, "", "half a"),
                (u, "stopped", "[your pass was stopped by x]"),
                (a, wrong, &two),
                (u, wrong, note),
                (a, "", &cut),
            ],
            vec![
                (a, wrong, one.clone()),
                (u, wrong, note.into()),
                (a, "", "half a".into()),
                (u, "stopped", "[your pass was stopped by x]".into()),
                (a, wrong, two.clone()),
                (u, wrong, note.into()),
                (a, "", cut.clone()),
            ],
        ),
        (
            "an answer with a call corrects as one of text alone does",
            vec![(a, wrong, &one), (u, wrong, note), (a, "", send)],
            vec![(a, "", format!("One.\n\n{send}"))],
        ),
        (
            "a stored answer of an old chat that ends in a `done` call keeps the view it had",
            vec![
                (a, wrong, &one),
                (u, wrong, note),
                (a, "", OLD_DONE),
                (u, "", "next"),
            ],
            vec![
                (a, "", format!("One.\n\n{OLD_DONE}")),
                (u, "", "next".into()),
            ],
        ),
        (
            "the right answer after a stop does, and a later wrong answer waits for its own",
            vec![
                (a, wrong, &one),
                (u, wrong, note),
                (a, "", STOP),
                (u, "", "next"),
                (a, "", DONE),
                (a, wrong, &two),
                (u, wrong, note),
            ],
            vec![
                (a, "", format!("One.\n\n{STOP}")),
                (u, "", "next".into()),
                (a, "", DONE.into()),
                (a, wrong, two.clone()),
                (u, wrong, note.into()),
            ],
        ),
    ];
    let d = crate::dialect::for_model("", None);
    for (what, rows, view) in cases {
        let stored: Vec<Value> = (1..)
            .zip(&rows)
            .map(|(id, (role, kind, text))| {
                let mut r = json!({"id": id, "role": role, "content": text});
                if !kind.is_empty() {
                    r["kind"] = json!(kind);
                }
                r
            })
            .collect();
        let read = stored.iter().cloned().map(Into::into).collect();
        let (left, gone) = crate::machine::without_corrected(read, d);
        let got: Vec<(&str, &str, String)> = left
            .iter()
            .map(|r| {
                let field = |k: &str| r[k].as_str().unwrap_or("");
                (field("role"), field("kind"), text_of(r).to_string())
            })
            .collect();
        assert_eq!(got, view, "{what}");
        let kept: Vec<i64> = left.iter().filter_map(|r| r["id"].as_i64()).collect();
        assert!(
            stored
                .iter()
                .filter_map(|r| r["id"].as_i64())
                .all(|id| kept.contains(&id) != gone.contains(&id)),
            "{what}: every row stays or is told gone"
        );
    }
}

/// A send that does not wait for the chat to go quiet (a held pass would never).
async fn raw_send(rig: &Rig, text: &str) -> Value {
    fantastic_kernel::test_support::send_settled(
        &rig.kernel,
        vec![Item::new(
            rig.agent.clone(),
            json!({"type": "send", "text": text, "client_id": "t"}),
        )],
    )
    .await
    .remove(0)
    .result
}

/// S6 a message arriving in the middle of a pass follows the pass's answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s6_a_mid_pass_arrival_follows_the_answer_of_the_pass() {
    let rig = Rig::new(
        "mc_mid",
        None,
        Box::new(|n, _| if n == 2 { foreign_call() } else { done(n) }),
    )
    .await;
    rig.say("one").await;
    rig.say("two").await;
    let gate = rig.s.hold_next();
    let sent = raw_send(&rig, "three").await;
    assert_eq!(sent["accepted"], json!(true), "{sent}");
    assert!(until_passes(&rig.s, 3).await, "the pass never started");
    for text in ["arrival-a", "arrival-b"] {
        let r = raw_send(&rig, text).await;
        assert_eq!(r["accepted"], json!(true), "{r}");
    }
    gate.notify_one();
    assert!(
        crate::tests::settle(&rig.kernel).await,
        "the agents never went quiet"
    );
    rig.say("four").await;
    let reqs = assert_extends(&rig.s, &[(4, 2)]);
    let all = serde_json::to_string(reqs.last().unwrap()).unwrap();
    assert!(
        all.contains("arrival-a") && all.contains("arrival-b"),
        "{all}"
    );
}

/// S7 two large replies in one batch: each is folded from its first send.
async fn two_large_batch(tag: &str) -> Rig {
    let own = Arc::new(std::sync::Mutex::new(String::new()));
    let o2 = Arc::clone(&own);
    let rig = Rig::new(
        tag,
        Some(1_000_000),
        Box::new(move |n, _| {
            if n == 0 {
                let leg = o2.lock().unwrap().clone();
                format!(
                    "{}\n{}",
                    call_envelope(
                        &leg,
                        json!({"type": "read", "path": "alpha.txt"}),
                        Some("self")
                    ),
                    call_envelope(
                        &leg,
                        json!({"type": "read", "path": "beta.txt"}),
                        Some("self")
                    ),
                )
            } else {
                done(n)
            }
        }),
    )
    .await;
    *own.lock().unwrap() = format!("ff_{}", rig.agent);
    let root = rig._tmp.path().join(".fantastic");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("alpha.txt"), "a".repeat(AUTOFOLD_AT * 4 + 400)).unwrap();
    std::fs::write(root.join("beta.txt"), "b".repeat(AUTOFOLD_AT * 4 + 400)).unwrap();
    rig.say("read both").await;
    rig.say("again").await;
    rig.say("and again").await;
    rig
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s7_two_large_replies_in_one_batch_each_fold_from_the_first_send() {
    let rig = two_large_batch("mc_two").await;
    let reqs = assert_append_only(&rig.s, 1);
    let seen = serde_json::to_string(&reqs[1]).unwrap();
    assert!(
        !seen.contains(&"a".repeat(1000)) && !seen.contains(&"b".repeat(1000)),
        "both folded on first send"
    );
    let counts: Vec<usize> = reqs
        .iter()
        .map(|r| {
            serde_json::to_string(r)
                .unwrap()
                .matches("<folded id=")
                .count()
        })
        .collect();
    assert_eq!(
        counts.last(),
        Some(&2),
        "{counts:?} {:?}",
        reqs.iter()
            .map(|r| r
                .iter()
                .map(|m| text_of(m).chars().take(60).collect::<String>())
                .collect::<Vec<_>>())
            .collect::<Vec<_>>()
    );
}

/// Each reply of the batch has its own id in its tag, and is folded, summarised and kept on its own.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s7b_two_large_replies_of_one_batch_each_keep_their_own_summary() {
    let rig = two_large_batch("mc_two_sum").await;
    let reqs = assert_append_only(&rig.s, 1);
    let folds: Vec<String> = reqs
        .last()
        .unwrap()
        .iter()
        .map(|m| text_of(m).to_string())
        .filter(|t| t.contains("<folded id="))
        .collect();
    assert_eq!(folds.len(), 2, "{folds:#?}");
    let tag = |t: &str| t.split(" · ").next().unwrap().to_string();
    assert_ne!(
        tag(&folds[0]),
        tag(&folds[1]),
        "each reply names its own id: {folds:#?}"
    );
    assert!(
        folds[0].ends_with("SUMMARY-1") && folds[1].ends_with("SUMMARY-2"),
        "one summary for each fold: {folds:#?}"
    );
}

// ─── images ─────────────────────────────────────────────────────────────────

fn png(w: u32, h: u32) -> Vec<u8> {
    let img = image::RgbImage::from_fn(w, h, |x, y| {
        image::Rgb([
            (x * 7 % 256) as u8,
            (y * 13 % 256) as u8,
            ((x * y) % 256) as u8,
        ])
    });
    let mut out = Vec::new();
    image::DynamicImage::ImageRgb8(img)
        .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .unwrap();
    out
}

/// A chat whose model sees images, with `pic.png` in its folder; with `recall` it recalls
/// the image row at its request 1, the row id written as `recall` gives it, and answers
/// the rest.
async fn image_chat(tag: &str, recall: Option<fn(usize) -> Value>) -> Rig {
    let own = Arc::new(std::sync::Mutex::new(None::<AgentId>));
    let o2 = Arc::clone(&own);
    let row = Arc::new(AtomicUsize::new(0));
    let r2 = Arc::clone(&row);
    let rig = Rig::new(
        tag,
        None,
        Box::new(move |n, _| match r2.load(Ordering::SeqCst) {
            id if n == 1 && id > 0 => match recall {
                Some(written) => call_envelope(
                    o2.lock().unwrap().as_ref().unwrap().as_str(),
                    json!({"type": "recall", "id": written(id)}),
                    None,
                ),
                None => done(n),
            },
            _ => done(n),
        }),
    )
    .await;
    *own.lock().unwrap() = Some(rig.agent.clone());
    rig.update(json!({
        "file_bridge_id": format!("ff_{}", rig.agent),
        "provider_capabilities": {"provider": "x", "model": "test-model",
            "capabilities": {"images": true, "max_images": 5, "max_bytes": 5_000_000, "max_pixels": 1_150_000}},
    }))
    .await;
    let dir = rig._tmp.path().join(".fantastic");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("pic.png"), png(64, 48)).unwrap();
    let r = rig.verb(json!({"type": "send", "text": "look", "images": [{"path": "pic.png"}], "client_id": "probe"})).await;
    assert!(r.get("error").is_none(), "{r}");
    assert!(crate::tests::settle(&rig.kernel).await);
    let id = rig
        .rows()
        .await
        .iter()
        .find(|r| r["images"].is_array())
        .and_then(|r| r["id"].as_i64())
        .expect("the image row");
    row.store(id as usize, Ordering::SeqCst);
    rig.say("and now").await;
    rig.say("and then").await;
    rig.say("last").await;
    rig
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s8_an_image_row_never_changes_once_the_request_that_sent_it_is_sent() {
    let rig = image_chat("mc_img", None).await;
    assert_append_only(&rig.s, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s8b_a_recall_of_an_image_arrives_as_a_new_row_and_moves_nothing() {
    // the recall's reply is a new row at the end, carrying the image
    let rig = image_chat("mc_img_recall", Some(|id| json!(id))).await;
    let reqs = assert_append_only(&rig.s, 1);
    let last = reqs.last().unwrap();
    let carrying: Vec<&Value> = last.iter().filter(|m| m.get("images").is_some()).collect();
    assert_eq!(
        carrying.len(),
        2,
        "the image row and the recall's reply row: {carrying:?}"
    );
    assert!(
        text_of(carrying[1]).contains("[reply to "),
        "{}",
        text_of(carrying[1])
    );
}

/// #1325: a call form that marks no types writes the row id as text. The recall reads it as
/// the number it is, and so does the route that puts the image on the reply row.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_recall_of_an_image_by_an_id_written_as_text_carries_the_image() {
    let rig = image_chat("mc_img_text_id", Some(|id| json!(id.to_string()))).await;
    let reqs = rig.chats();
    let last = reqs.last().unwrap();
    let carrying = last.iter().filter(|m| m.get("images").is_some()).count();
    assert_eq!(carrying, 2, "the image row and the recall's reply row");
}

/// A chat whose model takes `limit` images per request; `recall_at`: the request at which the
/// model recalls the first image row.
async fn limit_chat(tag: &str, limit: i64, recall_at: Option<usize>) -> (Rig, Arc<AtomicUsize>) {
    let own = Arc::new(std::sync::Mutex::new(None::<AgentId>));
    let o2 = Arc::clone(&own);
    let first = Arc::new(AtomicUsize::new(0));
    let f2 = Arc::clone(&first);
    let rig = Rig::new(
        tag,
        None,
        Box::new(move |n, _| match f2.load(Ordering::SeqCst) {
            id if Some(n) == recall_at && id > 0 => {
                recall_of(o2.lock().unwrap().as_ref().unwrap(), id as i64)
            }
            _ => done(n),
        }),
    )
    .await;
    *own.lock().unwrap() = Some(rig.agent.clone());
    rig.update(json!({
        "file_bridge_id": format!("ff_{}", rig.agent),
        "provider_capabilities": {"provider": "x", "model": "test-model",
            "capabilities": {"images": true, "max_images": limit, "max_bytes": 5_000_000, "max_pixels": 1_150_000}},
    }))
    .await;
    let dir = rig._tmp.path().join(".fantastic");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("pic.png"), png(64, 48)).unwrap();
    (rig, first)
}

async fn say_image(rig: &Rig, text: &str) -> Option<i64> {
    let r = rig.verb(json!({"type": "send", "text": text, "images": [{"path": "pic.png"}], "client_id": "probe"})).await;
    assert!(r.get("error").is_none(), "{r}");
    assert!(crate::tests::settle(&rig.kernel).await);
    rig.rows()
        .await
        .iter()
        .rev()
        .find(|r| r["images"].is_array())
        .and_then(|r| r["id"].as_i64())
}

/// S20 N whole images, then a new one: ONE compaction, the new image whole, the old ones
/// placeholders, and the requests after it extend each other.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s20_a_new_image_past_the_limit_is_one_compaction_and_the_old_ones_become_placeholders() {
    let (rig, _) = limit_chat("mc_limit", 3, None).await;
    for n in 0..3 {
        say_image(&rig, &format!("pic {n}")).await;
    }
    assert_append_only(&rig.s, 1);
    say_image(&rig, "pic new").await;
    rig.say("after one").await;
    rig.say("after two").await;
    let reqs = rig.chats();
    let at: Vec<usize> = breaks(&reqs).into_iter().map(|(k, _)| k).collect();
    assert_eq!(
        at,
        vec![3],
        "one compaction, at the new image's request: {:#?}",
        breaks(&reqs)
    );
    for (k, r) in reqs.iter().enumerate().skip(3) {
        let whole: Vec<&str> = r
            .iter()
            .filter(|m| m.get("images").is_some())
            .map(text_of)
            .collect();
        assert_eq!(
            whole.len(),
            1,
            "request {k}: only the new image is whole: {whole:?}"
        );
        assert!(whole[0].contains("pic new"), "request {k}: {whole:?}");
        let anchors = r
            .iter()
            .filter(|m| text_of(m).contains("<image id="))
            .count();
        assert_eq!(
            anchors, 3,
            "request {k}: the three old ones are placeholders"
        );
    }
}

/// S21 a recall of an old image at the limit shows the image: its reply row is whole, the
/// older image rows become placeholders.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s21_a_recall_of_an_old_image_at_the_limit_shows_the_image() {
    let (rig, first) = limit_chat("mc_limit_recall", 2, Some(2)).await;
    let id = say_image(&rig, "pic 0").await.expect("the image row");
    first.store(id as usize, Ordering::SeqCst);
    say_image(&rig, "pic 1").await;
    rig.say("recall it").await;
    rig.say("and on").await;
    let reqs = rig.chats();
    let last = reqs.last().unwrap();
    let whole: Vec<&Value> = last.iter().filter(|m| m.get("images").is_some()).collect();
    assert_eq!(
        whole.len(),
        1,
        "only the recall's reply row is whole: {whole:?}"
    );
    assert!(
        text_of(whole[0]).contains("[reply to "),
        "{}",
        text_of(whole[0])
    );
    assert!(
        last.iter()
            .filter(|m| text_of(m).contains("<image id="))
            .count()
            >= 2,
        "the older rows are placeholders"
    );
    let at: Vec<usize> = breaks(&reqs).into_iter().map(|(k, _)| k).collect();
    assert_eq!(at.len(), 1, "one compaction: {at:?}");
}

/// The `provider_capabilities` of a chat whose model takes one image per request.
fn one_image_model() -> Value {
    json!({"provider": "x", "model": "test-model",
           "capabilities": {"images": true, "max_images": 1, "max_bytes": 5_000_000, "max_pixels": 1_150_000}})
}

/// The `provider_capabilities` of a chat whose model sees no images.
fn text_model() -> Value {
    json!({"provider": "x", "model": "text-model", "capabilities": {}})
}

/// Every image part of the chat's rows, with the bytes the chat's store holds under its ref.
async fn images_kept(rig: &Rig) -> Vec<(Value, Vec<u8>)> {
    let parts: Vec<Value> = rig
        .rows()
        .await
        .iter()
        .filter_map(|r| r["images"].as_array().cloned())
        .flatten()
        .collect();
    let mut out = Vec::new();
    for p in parts {
        let r = p["ref"].as_str().expect("a ref").to_string();
        let (agent, kernel) = (rig.agent.clone(), Arc::clone(&rig.kernel));
        let bytes = fantastic_kernel::test_support::as_agent(agent.clone(), async move {
            crate::memory::get_bytes(&agent, &kernel, &r)
                .await
                .expect("the bytes are in the store")
                .1
        })
        .await;
        out.push((p, bytes));
    }
    out
}

/// How the message of `req` that opens with `text` shows its image: `image` (whole),
/// `anchor` (the placeholder line) or `alt` (the line for a model that cannot see it).
fn image_form(req: &[Value], text: &str) -> &'static str {
    let m = req
        .iter()
        .find(|m| text_of(m).starts_with(text))
        .unwrap_or_else(|| panic!("no message opening {text:?} in {req:#?}"));
    match (m.get("images").is_some(), text_of(m)) {
        (true, _) => "image",
        (false, t) if t.contains("<image id=") => "anchor",
        (false, t) if t.contains("not shown to this model") => "alt",
        _ => panic!("the message {text:?} shows no image: {m}"),
    }
}

/// S25 (#622) one chat, two images, over a model that takes one per request, then a model
/// that sees none, then the first model again: the first image is whole until the second
/// one compacts it to its anchor; on the text model both rows stand in as alt text and no
/// request carries an image; back on the image model the second image is whole again and
/// the first stays the anchor the compaction made it. The breaks are the compaction and the
/// two model changes, nowhere else, and the rows and the store's bytes never change.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s25_an_image_goes_whole_then_anchor_then_alt_on_a_text_model_and_back() {
    let (rig, _) = limit_chat("mc_img_swap", 1, None).await;
    let dir = rig._tmp.path().join(".fantastic");
    std::fs::write(dir.join("pic2.png"), png(40, 30)).unwrap();
    say_image(&rig, "A look")
        .await
        .expect("the first image row");
    rig.say("A2 and now").await;
    let r = rig.verb(json!({"type": "send", "text": "B second", "images": [{"path": "pic2.png"}], "client_id": "probe"})).await;
    assert!(r.get("error").is_none(), "{r}");
    assert!(crate::tests::settle(&rig.kernel).await);
    rig.say("B2 after").await;
    let kept = images_kept(&rig).await;
    assert_eq!(kept.len(), 2, "{kept:?}");
    rig.update(json!({"provider_capabilities": text_model()}))
        .await;
    rig.say("T1 plain").await;
    rig.say("T2 plain").await;
    rig.update(json!({"provider_capabilities": one_image_model()}))
        .await;
    rig.say("I1 back").await;
    rig.say("I2 back").await;
    let reqs = rig.chats();
    assert_eq!(reqs.len(), 8, "one chat request per message: {reqs:#?}");
    let forms = |k: usize| {
        (
            image_form(&reqs[k], "A look"),
            if k >= 2 {
                image_form(&reqs[k], "B second")
            } else {
                "-"
            },
        )
    };
    assert_eq!(forms(0), ("image", "-"));
    assert_eq!(
        forms(1),
        ("image", "-"),
        "an answered image row stays whole"
    );
    assert_eq!(
        forms(2),
        ("anchor", "image"),
        "the second image compacts the first"
    );
    assert_eq!(forms(3), ("anchor", "image"));
    for k in [4, 5] {
        assert_eq!(
            forms(k),
            ("alt", "alt"),
            "request {k}: the text model is shown alt text"
        );
        assert!(
            reqs[k].iter().all(|m| m.get("images").is_none()),
            "request {k} carries no image"
        );
    }
    for k in [6, 7] {
        assert_eq!(
            forms(k),
            ("anchor", "image"),
            "request {k}: back on the image model"
        );
    }
    // the cached prefix holds within each model's span
    let at: Vec<usize> = breaks(&reqs).into_iter().map(|(k, _)| k).collect();
    assert_eq!(
        at,
        vec![2, 4, 6],
        "the compaction and the two model changes: {:#?}",
        breaks(&reqs)
    );
    // the store and the rows are as they were before the swaps
    assert_eq!(
        images_kept(&rig).await,
        kept,
        "the parts and the bytes never changed"
    );
}

/// S25b (#622) a recall of an image row on a model that cannot see images: the recall's
/// reply row carries no image and says the row's images are not shown to this model; the
/// image row keeps its alt text, the requests extend each other and the store is unchanged.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s25b_a_recall_on_a_model_that_cannot_see_returns_the_stand_in() {
    let (rig, first) = limit_chat("mc_img_alt_recall", 5, Some(1)).await;
    rig.update(json!({"provider_capabilities": text_model()}))
        .await;
    let id = say_image(&rig, "A look").await.expect("the image row");
    first.store(id as usize, Ordering::SeqCst);
    let kept = images_kept(&rig).await;
    rig.say("recall it").await;
    rig.say("and on").await;
    let reqs = assert_append_only(&rig.s, 1);
    let last = reqs.last().unwrap();
    assert!(
        last.iter().all(|m| m.get("images").is_none()),
        "no request carries an image: {last:#?}"
    );
    assert_eq!(image_form(last, "A look"), "alt");
    let hidden = crate::model_format::fill(
        crate::model_format::texts::RECALL_IMAGES_HIDDEN,
        &[("n", "1")],
    );
    let replies: Vec<&str> = last
        .iter()
        .filter(|m| m["role"] != "system")
        .map(text_of)
        .filter(|t| t.contains("[reply to "))
        .collect();
    assert_eq!(replies.len(), 1, "the recall's reply row: {last:#?}");
    assert!(replies[0].contains(&hidden), "{}", replies[0]);
    assert_eq!(images_kept(&rig).await, kept, "the store is unchanged");
}

/// S25c (#622) an image stored under roomy limits, then a switch to a model whose per-image
/// limit it passes: by pixels, then by bytes. The row shows alt text while it does not fit
/// (no request carries an image), whole again on the roomy model, and the rows and the
/// store's bytes never change. The breaks are the model changes only.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s25c_an_image_over_the_limits_of_the_model_switched_to_is_alt_text_and_whole_again_back() {
    let (rig, _) = limit_chat("mc_img_size", 5, None).await;
    say_image(&rig, "A look").await.expect("the image row");
    rig.say("A2 and now").await;
    let kept = images_kept(&rig).await;
    assert_eq!(kept.len(), 1, "{kept:?}");
    let (width, height, size) = (
        kept[0].0["width"].as_i64().unwrap(),
        kept[0].0["height"].as_i64().unwrap(),
        kept[0].1.len() as i64,
    );
    let model = |pixels: i64, bytes: i64| {
        json!({"provider": "x", "model": "limited-model",
               "capabilities": {"images": true, "max_images": 5, "max_bytes": bytes, "max_pixels": pixels}})
    };
    rig.update(json!({"provider_capabilities": model(width * height - 1, 5_000_000)}))
        .await;
    rig.say("P1 fewer pixels").await;
    rig.update(json!({"provider_capabilities": model(1_150_000, size - 1)}))
        .await;
    rig.say("B1 fewer bytes").await;
    rig.update(json!({"provider_capabilities": model(width * height, size)}))
        .await;
    rig.say("E1 exactly at the limits").await;
    rig.update(json!({"provider_capabilities": one_image_model()}))
        .await;
    rig.say("R1 roomy again").await;
    let reqs = rig.chats();
    assert_eq!(reqs.len(), 6, "one chat request per message: {reqs:#?}");
    let forms: Vec<&str> = reqs.iter().map(|r| image_form(r, "A look")).collect();
    assert_eq!(
        forms,
        ["image", "image", "alt", "alt", "image", "image"],
        "{forms:?}"
    );
    for k in [2, 3] {
        assert!(
            reqs[k].iter().all(|m| m.get("images").is_none()),
            "request {k} carries no image"
        );
    }
    let at: Vec<usize> = breaks(&reqs).into_iter().map(|(k, _)| k).collect();
    assert_eq!(
        at,
        vec![2, 4],
        "the pixel limit and the exact fit change the form; the byte limit keeps alt: {:#?}",
        breaks(&reqs)
    );
    assert_eq!(
        images_kept(&rig).await,
        kept,
        "the parts and the bytes never changed"
    );
}

// ─── planned transitions ────────────────────────────────────────────────────

/// A clear is a planned rewrite: the break is at the clear and nowhere else.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s9_a_clear_is_a_planned_break_and_the_requests_after_it_extend_each_other() {
    let rig = Rig::new("mc_clear", None, done_answer()).await;
    rig.say("one").await;
    rig.say("two").await;
    let r = rig
        .verb(json!({"type": "context_clear", "why": "next"}))
        .await;
    assert!(r.get("error").is_none(), "{r}");
    rig.say("three").await;
    rig.say("four").await;
    let reqs = rig.chats();
    let at: Vec<usize> = breaks(&reqs).into_iter().map(|(k, _)| k).collect();
    assert_eq!(
        at,
        vec![2],
        "the one break is the request after the clear: {:#?}",
        breaks(&reqs)
    );
}

/// A `context_fold` is a planned rewrite: only its request breaks.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s10_a_context_fold_is_a_planned_break_and_the_requests_after_it_extend_each_other() {
    let rig = Rig::new("mc_fold", None, done_answer()).await;
    rig.say("one").await;
    rig.say("two").await;
    let rows = rig.rows().await;
    let ids: Vec<i64> = rows
        .iter()
        .filter(|r| {
            r["kind"].is_null() && ["user", "assistant"].contains(&r["role"].as_str().unwrap_or(""))
        })
        .filter_map(|r| r["id"].as_i64())
        .collect();
    let r = rig.verb(json!({"type": "context_fold", "from": ids[0], "to": ids[1], "summary": "the first exchange"})).await;
    assert!(r.get("error").is_none(), "{r}");
    rig.say("three").await;
    rig.say("four").await;
    let reqs = rig.chats();
    let at: Vec<usize> = breaks(&reqs).into_iter().map(|(k, _)| k).collect();
    assert_eq!(
        at,
        vec![2],
        "the one break is the request after the fold: {:#?}",
        breaks(&reqs)
    );
}

/// A restart with a changed system prompt is a planned rewrite of the system block only.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s11_a_restart_with_a_changed_system_prompt_rewrites_the_system_block_only() {
    let rig = Rig::new("mc_restart", None, done_answer()).await;
    rig.say("one").await;
    rig.say("two").await;
    rig.update(json!({"system_prompt": "You are the changed role."}))
        .await;
    // a restart: the chat's RAM is gone, its records stay
    crate::state::drop_state(&rig.kernel, &rig.agent);
    rig.say("three").await;
    rig.say("four").await;
    let reqs = rig.chats();
    let broke = breaks(&reqs);
    assert_eq!(
        broke.iter().map(|(k, _)| *k).collect::<Vec<_>>(),
        vec![2],
        "{broke:#?}"
    );
    assert!(
        broke[0].1.starts_with("message 0 (\"system\")"),
        "only the system block differs: {broke:#?}"
    );
    assert_eq!(
        first_difference(&reqs[1][1..], &reqs[2][1..]),
        None,
        "the rest of the history is as sent"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s12_a_live_system_prompt_edit_does_not_change_the_running_chat() {
    let rig = Rig::new("mc_live_edit", None, done_answer()).await;
    rig.say("one").await;
    rig.update(json!({"system_prompt": "You are the changed role."}))
        .await;
    rig.say("two").await;
    rig.say("three").await;
    assert_append_only(&rig.s, 1);
}

/// A compaction the window forces: its request is the one planned break.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s13_a_compaction_is_a_planned_break_and_the_requests_after_it_extend_each_other() {
    let rig = Rig::new("mc_compact", Some(8000), done_answer()).await;
    for t in ["one", "two", "three"] {
        rig.say(t).await;
    }
    // one message that takes the prompt over TRIGGER of the window, then small turns
    rig.say(&format!(
        "a long paste: {}",
        "padding words go here ".repeat(1000)
    ))
    .await;
    for t in ["five", "six", "seven", "eight", "nine"] {
        rig.say(t).await;
    }
    let rows = rig.rows().await;
    assert!(
        rows.iter().any(|r| r["kind"] == json!("view")),
        "the window forced a compaction"
    );
    let reqs = rig.chats();
    let at: Vec<usize> = breaks(&reqs).into_iter().map(|(k, _)| k).collect();
    // the compacting request (3) is the planned break; the next one extends it
    assert_eq!(at, vec![3], "{:#?}", breaks(&reqs));
    // the notice is a stored row: the requests after the compacting one still carry it
    for (k, r) in reqs.iter().enumerate().skip(3) {
        assert!(
            text_of(&r[1]).starts_with("[context-notice]"),
            "request {k} message 1: {}",
            text_of(&r[1])
        );
    }
}

/// A window that stays full compacts once, lands at `LOW`, and the requests after it extend
/// each other byte for byte until the trigger is reached again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s14_a_compaction_lands_at_low_and_the_requests_after_it_extend_until_the_next() {
    let rig = Rig::new("mc_low", Some(12_000), done_answer()).await;
    for n in 0..45 {
        rig.say(&format!(
            "turn {n}: {}",
            "padding words go here ".repeat(100)
        ))
        .await;
    }
    let reqs = rig.chats();
    let at: Vec<usize> = breaks(&reqs).into_iter().map(|(k, _)| k).collect();
    assert!(
        at.len() >= 2,
        "a full window compacts more than once in 45 turns: {at:?}"
    );
    // each compaction lands low: the requests between two of them extend each other, and
    // the next compaction comes several requests later, not on the very next one
    assert!(
        at.windows(2).all(|w| w[1] - w[0] >= 3),
        "compactions {at:?} are not adjacent"
    );
    for k in at {
        assert!(
            text_of(&reqs[k][1]).starts_with("[context-notice]"),
            "request {k}: {}",
            text_of(&reqs[k][1])
        );
    }
}

/// The messages of a request that are a compaction notice.
fn notices(req: &[Value]) -> usize {
    req.iter()
        .filter(|m| text_of(m).starts_with("[context-notice]"))
        .count()
}

/// S16 a second compaction replaces the first notice (one notice in every request) and its
/// summary covers the first's; a clear starts a thread with none.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s16_a_second_compaction_replaces_and_covers_the_first_notice_and_a_clear_drops_it() {
    let rig = Rig::new("mc_chain", Some(12_000), done_answer()).await;
    for n in 0..45 {
        rig.say(&format!(
            "turn {n}: {}",
            "padding words go here ".repeat(100)
        ))
        .await;
    }
    let reqs = rig.chats();
    assert!(
        breaks(&reqs).len() >= 2,
        "two compactions: {:?}",
        breaks(&reqs).iter().map(|(k, _)| *k).collect::<Vec<_>>()
    );
    for (k, r) in reqs.iter().enumerate() {
        assert!(notices(r) <= 1, "request {k} holds {} notices", notices(r));
    }
    // the summary of the second compaction was asked over the first notice (SUMMARY-1)
    let covers = summary_asks(&rig.s)
        .iter()
        .any(|m| notices(&covered(m)[..1]) == 1 && text_of(&covered(m)[0]).contains("SUMMARY-1"));
    assert!(covers, "no later summary was asked over the first one");
    // a clear: the new thread carries no notice
    let r = rig
        .verb(json!({"type": "context_clear", "why": "next"}))
        .await;
    assert!(r.get("error").is_none(), "{r}");
    let before = rig.chats().len();
    for t in ["after one", "after two", "after three"] {
        rig.say(t).await;
    }
    let reqs = rig.chats();
    for (k, r) in reqs.iter().enumerate().skip(before) {
        assert_eq!(
            notices(r),
            0,
            "request {k} after the clear still carries a notice"
        );
    }
}

/// S17 a model switch keeps the block the run fixed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s17_a_model_switch_keeps_the_fixed_system_block() {
    let rig = Rig::new("mc_switch", None, done_answer()).await;
    rig.say("one").await;
    rig.update(json!({"model": "another-model"})).await;
    rig.say("two").await;
    rig.say("three").await;
    let reqs = assert_append_only(&rig.s, 1);
    assert_eq!(reqs.len(), 3);
}

/// S18 `truncate` lands at `LOW` like the others: it truncates once and the requests after it
/// extend each other until the trigger is reached again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s18_truncate_lands_at_low_and_the_requests_after_it_extend_until_the_next() {
    let rig = Rig::new("mc_trunc", Some(12_000), done_answer()).await;
    rig.update(json!({"context_strategy": "truncate"})).await;
    for n in 0..45 {
        rig.say(&format!(
            "turn {n}: {}",
            "padding words go here ".repeat(100)
        ))
        .await;
    }
    let reqs = rig.chats();
    let at: Vec<usize> = breaks(&reqs).into_iter().map(|(k, _)| k).collect();
    assert!(
        at.len() >= 2,
        "a full window truncates more than once in 45 turns: {at:?}"
    );
    assert!(
        at.windows(2).all(|w| w[1] - w[0] >= 3),
        "truncations {at:?} are not adjacent"
    );
}

/// S19 a recall writes its row in the order it keeps: before the messages stored while it ran,
/// and every request after it extends the one before.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s19_a_recall_row_is_written_in_its_final_order_before_the_messages_that_were_unread() {
    let rig = Rig::new("mc_recall_order", None, done_answer()).await;
    rig.say("one").await;
    rig.say("two").await;
    let gate = rig.s.hold_next();
    let sent = raw_send(&rig, "three").await;
    assert_eq!(sent["accepted"], json!(true), "{sent}");
    assert!(until_passes(&rig.s, 3).await, "the pass never started");
    let r = raw_send(&rig, "arrival-a").await;
    assert_eq!(r["accepted"], json!(true), "{r}");
    gate.notify_one();
    assert!(
        crate::tests::settle(&rig.kernel).await,
        "the agents never went quiet"
    );
    let out = rig.verb(json!({"type": "context_recall"})).await;
    assert!(out.get("error").is_none(), "{out}");
    rig.say("four").await;
    rig.say("five").await;
    let reqs = rig.chats();
    let last = reqs.last().unwrap();
    let at = |needle: &str| {
        last.iter()
            .position(|m| text_of(m).contains(needle))
            .unwrap_or_else(|| panic!("{needle} is not in the last request"))
    };
    assert!(
        at("[recall") < at("four"),
        "the recall row is listed where it was written, before the later messages"
    );
    let from = reqs.len() - 2;
    assert!(
        breaks(&reqs).iter().all(|(k, _)| *k < from),
        "the requests after the recall extend each other: {:#?}",
        breaks(&reqs)
    );
}

/// S15 a message stored while a compaction's summary is asked is in every later request.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s15_an_arrival_during_a_compactions_summary_wait_is_in_every_later_request() {
    let rig = Rig::new("mc_wait", Some(10_000), done_answer()).await;
    // enough turns before the paste that the compaction has rows to summarise
    for n in 0..10 {
        rig.say(&format!(
            "turn {n}: {}",
            "padding words go here ".repeat(40)
        ))
        .await;
    }
    // the paste takes the prompt over TRIGGER: its pass asks a summary first, held here
    let before_paste = rig.s.passes_served();
    let gate = rig.s.hold_next();
    let sent = raw_send(
        &rig,
        &format!("a long paste: {}", "padding words go here ".repeat(1000)),
    )
    .await;
    assert_eq!(sent["accepted"], json!(true), "{sent}");
    let before = before_paste;
    assert!(
        until_passes(&rig.s, before + 1).await,
        "the summary was never asked: {before} served"
    );
    assert!(
        is_task(rig.s.requests.lock().unwrap().last().unwrap()),
        "the held request is the summary's"
    );
    let r = raw_send(&rig, "ARRIVAL-DURING-WAIT").await;
    assert_eq!(r["accepted"], json!(true), "{r}");
    gate.notify_one();
    assert!(
        crate::tests::settle(&rig.kernel).await,
        "the agents never went quiet"
    );
    rig.say("later one").await;
    rig.say("later two").await;
    let reqs = rig.chats();
    let at = reqs
        .iter()
        .position(|r| {
            serde_json::to_string(r)
                .unwrap()
                .contains("ARRIVAL-DURING-WAIT")
        })
        .expect("the arrival was never sent");
    assert!(
        at + 2 < reqs.len(),
        "requests after the arrival: {at} of {}",
        reqs.len()
    );
    for (k, r) in reqs.iter().enumerate().skip(at) {
        assert!(
            serde_json::to_string(r)
                .unwrap()
                .contains("ARRIVAL-DURING-WAIT"),
            "request {k} lost the arrival"
        );
    }
}

// ─── PR2: the owner's example, end to end ───────────────────────────────────

/// THE OWNER'S EXAMPLE over three passes. A person asks the chat to read `big.txt` (over
/// `AUTOFOLD_AT`); the model thinks and reads. The reply arrives and is folded from its first
/// send, with its summary. The model thinks and `recall`s it: the body arrives as a NEW row,
/// whole, never refolded. Each request extends the last; the thoughts stay markers.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_owners_example_a_fold_with_its_summary_then_a_recall_row_then_the_thinking() {
    let own = Arc::new(std::sync::Mutex::new(None::<AgentId>));
    let o2 = Arc::clone(&own);
    let rig = Rig::new(
        "mc_owner",
        Some(1_000_000),
        Box::new(move |n, msgs| {
            let me = o2.lock().unwrap().clone().unwrap();
            match n {
                0 => format!(
                    "<think>PLAN-ONE</think>Reading it.\n{}",
                    call_envelope(
                        &format!("ff_{me}"),
                        json!({"type": "read", "path": "big.txt"}),
                        Some("self")
                    )
                ),
                1 => format!(
                    "<think>PLAN-TWO</think>I need the body.\n{}",
                    recall_of(
                        &me,
                        folded_id(msgs).unwrap_or_else(|| panic!(
                            "the fold: {}",
                            text_of(msgs.last().unwrap())
                                .chars()
                                .take(700)
                                .collect::<String>()
                        ))
                    )
                ),
                _ => format!("<think>PLAN-THREE</think>Done.\n{DONE}"),
            }
        }),
    )
    .await;
    *own.lock().unwrap() = Some(rig.agent.clone());
    let root = rig._tmp.path().join(".fantastic");
    std::fs::create_dir_all(&root).unwrap();
    let body: String = (0..9000).map(|i| format!("seg{i:05} ")).collect();
    std::fs::write(root.join("big.txt"), &body).unwrap();
    rig.say("read big.txt").await;

    let reqs = assert_append_only(&rig.s, 1);
    assert_eq!(reqs.len(), 3, "three passes");
    let (r1, r2, r3) = (&reqs[0], &reqs[1], &reqs[2]);
    // the text of each request, past the system block
    let flat = |r: &[Value]| serde_json::to_string(&r[1..]).unwrap();
    let (t1, t2, t3) = (flat(r1), flat(r2), flat(r3));
    assert!(!t1.contains("<folded"), "pass 1 holds no reply yet");

    // pass 2: the large reply is folded from its first send, carrying its summary; no body
    let fold_id = folded_id(r2).expect("pass 2 folds the large reply");
    let leg = format!("ff_{}", rig.agent);
    let fold = json_text(&format!(
        "<folded id=\"{fold_id}\" verb=\"read\" from=\"{leg}\" tokens=\""
    ));
    assert!(t2.contains(&fold), "{t2}");
    assert!(
        t2.contains("SUMMARY-1"),
        "the fold carries its summary: {t2}"
    );
    assert!(
        t2.contains(&json_text(&default_unfold(rig.agent.as_str(), fold_id))),
        "and the unfold call: {t2}"
    );
    assert!(
        !t2.contains("seg03500"),
        "the body was never sent in pass 2"
    );

    // pass 3: the recall arrives as a new row, whole; the fold row is as it was sent
    assert!(
        t3.contains("seg00000") && t3.contains("seg08999"),
        "the recall reply carries the whole body"
    );
    assert_eq!(
        t3.matches("seg03500").count(),
        1,
        "once: the body is in the recall row only"
    );
    assert_eq!(
        t3.matches(&fold).count(),
        1,
        "the fold is still the one row, not refolded"
    );
    assert_eq!(
        folded_id(r3),
        Some(fold_id),
        "no second fold: the recall row is not folded"
    );

    // the thoughts are markers, the same bytes in both requests
    assert!(
        !t2.contains("PLAN-") && !t3.contains("PLAN-"),
        "thinking never rides in the clear"
    );
    assert_eq!(
        t2.matches("<thought id=").count(),
        1,
        "pass 2 holds the first thought"
    );
    assert_eq!(t3.matches("<thought id=").count(), 2, "pass 3 holds both");
    assert_eq!(
        r2[..],
        r3[..r2.len()],
        "request 2 is a prefix of request 3, byte for byte"
    );
}

// ─── #960: a summary that says nothing ──────────────────────────────────────

/// How many summary tasks of a large reply the chat's provider was handed.
fn reply_summaries(s: &MockScript) -> usize {
    let head = crate::model_format::texts::KEEP_SUMMARY_ASK
        .split("{budget}")
        .next()
        .unwrap();
    s.requests
        .lock()
        .unwrap()
        .iter()
        .filter(|m| serde_json::to_string(m).unwrap().contains(head))
        .count()
}

/// The model's `keep` of the reply `pid`, with `done`.
fn keep_then_done(pid: i64, n: usize) -> String {
    format!(
        "{{\"name\":\"keep\",\"arguments\":{{\"of\":\"{pid}\",\"summary\":\"LATE-{n}\"}}}}\n{DONE}"
    )
}

/// S22 an empty summary: asked once, nothing kept, the fold goes plain and stays plain.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s22_an_empty_summary_folds_without_one_and_every_request_extends_the_last() {
    let rig = Rig::summarised(
        "mc_empty_sum",
        Some(1_000_000),
        done_answer(),
        Box::new(|_| String::new()),
    )
    .await;
    rig.say("go").await;
    rig.say_as_chat(&large_reply(9)).await;
    rig.say("again").await;
    rig.say("and again").await;
    let reqs = assert_append_only(&rig.s, 1);
    assert_eq!(reqs.len(), 4);
    assert_eq!(reply_summaries(&rig.s), 1, "one summary task for the reply");
    assert!(
        !rig.rows().await.iter().any(|r| r["kind"] == json!("keep")),
        "no keep row"
    );
    let seen = serde_json::to_string(&reqs[1]).unwrap();
    assert!(
        seen.contains("head=\\\"head line\\\"") && !seen.contains(&"x".repeat(1000)),
        "the plain fold from the first send"
    );
}

/// S23 the model keeps a reply after its fold was sent, with a summary and without: the
/// keep is stored, and no sent byte moves.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s23_a_keep_call_after_the_first_send_moves_no_byte() {
    for (tag, sum) in [("mc_late_kept", "THE-SUMMARY"), ("mc_late_plain", "")] {
        let sum = sum.to_string();
        let rig = Rig::summarised(
            tag,
            Some(1_000_000),
            Box::new(|n, _| {
                if n == 1 {
                    keep_then_done(9, n)
                } else {
                    done(n)
                }
            }),
            Box::new(move |_| sum.clone()),
        )
        .await;
        rig.say("go").await;
        rig.say_as_chat(&large_reply(9)).await;
        rig.say("again").await;
        rig.say("and again").await;
        let reqs = assert_append_only(&rig.s, 1);
        assert_eq!(reply_summaries(&rig.s), 1, "{tag}");
        assert!(
            rig.rows()
                .await
                .iter()
                .any(|r| r["kind"] == json!("keep") && r["summary"] == json!("LATE-1")),
            "{tag}: the keep is stored"
        );
        let folds: Vec<&str> = reqs
            .last()
            .unwrap()
            .iter()
            .map(text_of)
            .filter(|t| t.contains("<folded id="))
            .collect();
        assert_eq!(folds.len(), 1, "{tag}: {folds:?}");
        assert!(
            !folds[0].contains("LATE-1"),
            "{tag}: the fold shows no late keep: {}",
            folds[0]
        );
        assert_eq!(
            folds[0].ends_with("THE-SUMMARY"),
            tag == "mc_late_kept",
            "{tag}: the fold as first sent: {}",
            folds[0]
        );
    }
}

/// S24 a restart after a failed summary: the reply was sent without one, so the chat after
/// the restart sends it the same way, asks nothing, and every request extends the last.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s24_a_restart_after_a_failed_summary_moves_no_byte() {
    let rig = Rig::summarised(
        "mc_boot_sum",
        Some(1_000_000),
        done_answer(),
        Box::new(|n| {
            if n == 0 {
                String::new()
            } else {
                format!("SUMMARY-{n}")
            }
        }),
    )
    .await;
    rig.say_as_chat(&large_reply(9)).await;
    rig.say("one").await;
    // a restart: the chat's RAM is gone, its records stay
    crate::state::drop_state(&rig.kernel, &rig.agent);
    rig.say("two").await;
    rig.say("three").await;
    let reqs = assert_append_only(&rig.s, 1);
    assert_eq!(reqs.len(), 4);
    assert_eq!(
        reply_summaries(&rig.s),
        1,
        "a sent reply is never asked again, a restart included"
    );
    assert!(!serde_json::to_string(&reqs[3])
        .unwrap()
        .contains("SUMMARY-"));
}

// ─── a compaction and what crosses it (#1319) ───────────────────────────────

/// The summary requests of a compaction the model was sent, in order.
fn summary_asks(s: &MockScript) -> Vec<Vec<Value>> {
    every_request(s)
        .into_iter()
        .filter(|m| m.iter().any(|x| text_of(x).starts_with(SUMMARY_ASK)))
        .collect()
}

/// The messages a compaction's summary request is about: from the one after the system
/// block to the one its ask counts back to.
fn covered(req: &[Value]) -> &[Value] {
    let ask = req
        .iter()
        .position(|m| text_of(m).starts_with(SUMMARY_ASK))
        .expect("an ask");
    let said = text_of(&req[ask]);
    let after: usize = said
        .split("which stands ")
        .nth(1)
        .and_then(|t| t.split(' ').next())
        .and_then(|n| n.parse().ok())
        .unwrap_or_else(|| panic!("no count in {said}"));
    let from = said
        .split("from the message that begins \"")
        .nth(1)
        .unwrap_or_default();
    let opens: String = text_of(&req[1])
        .lines()
        .next()
        .unwrap_or_default()
        .trim_end()
        .chars()
        .take(80)
        .collect();
    assert!(
        from.starts_with(&opens),
        "{opens:?} is not where it begins: {said}"
    );
    &req[1..ask - after]
}

/// The stored rows of `kind`.
fn of_kind(rows: &[Value], kind: &str) -> usize {
    rows.iter().filter(|r| r["kind"] == json!(kind)).count()
}

/// Turns that a paste after them leaves to a compaction's summary, on a 10000-token window.
async fn some_turns(rig: &Rig) {
    for n in 0..10 {
        rig.say(&format!("TURN-{n} {}", "padding words go here ".repeat(40)))
            .await;
    }
}

/// A paste that takes that window over the trigger.
fn long_paste() -> String {
    format!("a long paste: {}", "padding words go here ".repeat(1000))
}

/// The chat's window is full, and the next `fails` summary requests get an HTTP 503.
async fn failing_summaries(rig: &Rig, fails: usize) {
    some_turns(rig).await;
    *rig.s.passes.lock().unwrap() = (0..fails)
        .map(|_| vec![ScriptEvent::HttpFail(503)])
        .collect();
    let left = AtomicUsize::new(fails);
    *rig.s.responder.lock().unwrap() = Some(Box::new(move |msgs: &[Value]| {
        if !is_task(msgs) {
            return Some(done(9));
        }
        let failed = left
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
            .is_ok();
        (!failed).then(|| "SUMMARY-OK".to_string())
    }));
}

/// A failed summary request is retried as the pass's own request is: the view it would have
/// made is not stored.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_compaction_summary_is_retried_with_the_pass() {
    let rig = Rig::new("mc_sum_retry", Some(10_000), done_answer()).await;
    rig.update(json!({"transport_retries": 1})).await;
    failing_summaries(&rig, 1).await;
    rig.say(&long_paste()).await;
    let asks = summary_asks(&rig.s);
    assert_eq!(asks[0], asks[1], "the summary is asked again");
    // the retry's own line is the newest row now, so the paste is covered too: over the
    // window beside the turns, it is a part of its own
    assert_eq!(asks.len(), 3);
    assert!(text_of(covered(&asks[2]).last().unwrap()).starts_with("a long paste"));
    assert_eq!(of_kind(&rig.rows().await, "compaction"), 1);
    let reqs = rig.chats();
    assert!(
        text_of(&reqs.last().unwrap()[1]).contains("SUMMARY-OK"),
        "{}",
        text_of(&reqs.last().unwrap()[1])
    );
}

/// With no retry the pass fails with the provider's error, and the next one compacts again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_compaction_summary_fails_the_pass_and_stores_no_view() {
    let rig = Rig::new("mc_sum_fail", Some(10_000), done_answer()).await;
    failing_summaries(&rig, 1).await;
    let before = rig.chats().len();
    rig.say(&long_paste()).await;
    let rows = rig.rows().await;
    assert_eq!(of_kind(&rows, "compaction"), 0, "a view was stored");
    let errors = crate::tests::error_rows(&rig.kernel, &rig.agent).await;
    assert!(errors.iter().any(|e| e.contains("503")), "{errors:?}");
    assert_eq!(rig.chats().len(), before, "nothing was asked");
    rig.say("go on").await;
    let reqs = rig.chats();
    assert!(text_of(&reqs.last().unwrap()[1]).contains("SUMMARY-OK"));
}

/// A stop while a compaction's summary is asked ends that request, and nothing of the
/// compaction is written.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_during_a_compaction_ends_its_summary() {
    let rig = Rig::new("mc_sum_stop", Some(10_000), done_answer()).await;
    some_turns(&rig).await;
    let served = rig.s.passes_served();
    let gate = rig.s.hold_next();
    raw_send(&rig, &long_paste()).await;
    assert!(until_passes(&rig.s, served + 1).await, "no summary asked");
    let r = rig.stop().await;
    assert_eq!(r["stopped"], json!(true), "{r}");
    gate.notify_one();
    assert!(crate::tests::settle(&rig.kernel).await);
    // a summary that was not ended writes its view by now; nothing tells when
    tokio::time::sleep(Duration::from_millis(200)).await;
    let rows = rig.rows().await;
    assert_eq!(of_kind(&rows, "compaction"), 0, "the stopped view landed");
    assert_eq!(rig.s.passes_served(), served + 1);
}

/// A summary asked after a link retry is the pass's to stop too: its execution is in the
/// pass's entry, though a request of the pass went out before it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_summary_asked_after_a_link_retry_can_be_stopped() {
    let rig = Rig::new("mc_sum_retry_stop", Some(10_000), done_answer()).await;
    rig.update(json!({"transport_retries": 1})).await;
    some_turns(&rig).await;
    *rig.s.passes.lock().unwrap() = [vec![ScriptEvent::HttpFail(503)]].into();
    *rig.s.responder.lock().unwrap() = None;
    let served = rig.s.passes_served();
    let first = rig.s.hold_next();
    raw_send(&rig, "go").await;
    assert!(
        until_passes(&rig.s, served + 1).await,
        "the pass never asked"
    );
    // the paste lands beside the request that fails: the retry has to compact
    raw_send(&rig, &long_paste()).await;
    let _never_opened = rig.s.hold_next();
    first.notify_one();
    assert!(until_passes(&rig.s, served + 2).await, "no summary asked");
    assert_eq!(summary_asks(&rig.s).len(), 1);
    let state = crate::state::state_for(&rig.kernel, &rig.agent);
    let execution = || {
        let cur = state.current_meta.lock().unwrap();
        cur.as_ref().and_then(|c| c.task_id.clone())
    };
    for _ in 0..200 {
        if execution().is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(execution().is_some(), "a stop has no execution to cancel");
    let r = rig.stop().await;
    assert_eq!(r["stopped"], json!(true), "{r}");
    assert!(crate::tests::settle(&rig.kernel).await);
    assert_eq!(of_kind(&rig.rows().await, "compaction"), 0);
}

/// A pause ends a summary's request too: the message is held, and the resume compacts once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pause_during_a_compaction_ends_its_summary() {
    let rig = Rig::new("mc_sum_pause", Some(10_000), done_answer()).await;
    some_turns(&rig).await;
    let served = rig.s.passes_served();
    let _never_opened = rig.s.hold_next();
    raw_send(&rig, &long_paste()).await;
    assert!(until_passes(&rig.s, served + 1).await, "no summary asked");
    let of = |t: &str| vec![Item::new(rig.agent.clone(), json!({"type": t}))];
    let r = fantastic_kernel::test_support::send_settled(&rig.kernel, of("pause")).await;
    assert_eq!(r[0].result["held"], json!(1), "{:?}", r[0].result);
    let r = fantastic_kernel::test_support::send_settled(&rig.kernel, of("resume")).await;
    assert_eq!(r[0].result["released"], json!(1), "{:?}", r[0].result);
    assert!(crate::tests::settle(&rig.kernel).await);
    assert_eq!(of_kind(&rig.rows().await, "compaction"), 1);
    let asks = summary_asks(&rig.s);
    assert_eq!(asks[0], asks[1], "the summary is asked again");
    // the resumed pass has a row after the paste, which is a part of its own then
    assert!(text_of(covered(&asks[2]).last().unwrap()).starts_with("a long paste"));
    assert_eq!(
        rig.s.passes_served(),
        served + 4,
        "one more summary, in two parts, and one request"
    );
}

/// A clear ends the pass in flight: its answer is not in the new thread.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_clear_ends_the_pass_in_flight() {
    let rig = Rig::new("mc_clear_pass", None, done_answer()).await;
    let gate = rig.s.hold_next();
    raw_send(&rig, "the old task").await;
    assert!(until_passes(&rig.s, 1).await, "the pass never asked");
    let r = fantastic_kernel::test_support::send_settled(
        &rig.kernel,
        vec![Item::new(
            rig.agent.clone(),
            json!({"type": "context_clear", "why": "next"}),
        )],
    )
    .await
    .remove(0)
    .result;
    assert!(r.get("cleared").is_some(), "{r}");
    gate.notify_one();
    assert!(crate::tests::settle(&rig.kernel).await);
    tokio::time::sleep(Duration::from_millis(100)).await;
    rig.say("the new task").await;
    let reqs = rig.chats();
    let last = &reqs.last().unwrap()[1..];
    assert!(
        !last.iter().any(|m| text_of(m).contains("Noted 0.")),
        "the old thread's answer is in the new one: {last:?}"
    );
}

/// The summaries asked before a request do not take the request's own time.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_slow_summary_leaves_the_pass_its_whole_ceiling() {
    let rig = Rig::new("mc_sum_slow", Some(10_000), done_answer()).await;
    some_turns(&rig).await;
    set_root_timeout(&rig.kernel, json!(4.0));
    let served = rig.s.passes_served();
    let gate = rig.s.hold_next();
    raw_send(&rig, &long_paste()).await;
    assert!(until_passes(&rig.s, served + 1).await, "no summary asked");
    let asked = rig.s.hold_next();
    tokio::time::sleep(Duration::from_millis(2500)).await;
    gate.notify_one();
    assert!(until_passes(&rig.s, served + 2).await, "no request");
    tokio::time::sleep(Duration::from_millis(2500)).await;
    asked.notify_one();
    assert!(crate::tests::settle(&rig.kernel).await);
    let errors = crate::tests::error_rows(&rig.kernel, &rig.agent).await;
    assert!(errors.is_empty(), "{errors:?}");
}

/// A restart keeps the compacted view: its summary, and none of the rows it covers.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_after_a_compaction_keeps_its_view() {
    let rig = Rig::new("mc_boot_view", Some(10_000), done_answer()).await;
    some_turns(&rig).await;
    rig.say(&long_paste()).await;
    let reqs = rig.chats();
    let had = serde_json::to_string(reqs.last().unwrap()).unwrap();
    assert!(had.contains("SUMMARY-1") && !had.contains("TURN-1 "));
    rig.verb(json!({"type": "boot"})).await;
    rig.say("after the restart").await;
    let reqs = rig.chats();
    let last = reqs.last().unwrap();
    let text = serde_json::to_string(last).unwrap();
    assert!(text.contains("SUMMARY-1"), "the summary is gone");
    assert_eq!(notices(last), 1);
    assert!(
        !text.contains("TURN-1 ") && !text.contains("TURN-2 "),
        "covered rows came back"
    );
    assert!(text.contains("a long paste") && text.contains("after the restart"));
}

/// Every message a compaction drops is in the text its summary was asked over.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_compaction_summarises_every_row_it_drops() {
    let rig = Rig::new("mc_drop_sum", Some(20_000), done_answer()).await;
    for t in ["GOAL", "small one", "small two"] {
        rig.say(t).await;
    }
    for n in 0..6 {
        rig.say(&format!(
            "MARK-{n} {}",
            "padding words go here ".repeat(550)
        ))
        .await;
    }
    let asks: String = summary_asks(&rig.s)
        .iter()
        .map(|m| serde_json::to_string(covered(m)).unwrap())
        .collect();
    assert!(asks.contains("MARK-0"), "no compaction covered a paste");
    let reqs = rig.chats();
    let last = serde_json::to_string(reqs.last().unwrap()).unwrap();
    for n in 0..6 {
        let mark = format!("MARK-{n} ");
        assert!(
            last.contains(&mark) || asks.contains(&mark),
            "{mark}is neither kept nor summarised"
        );
    }
}

/// THE CHAT ITSELF IS ASKED (#1319): the summary's request of `compact` is the chat's last
/// request, the rows since, and one ask; the ask and its answer are no rows and are in no
/// later request; a call the answer writes is text of the notice and never runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_compactions_summary_is_asked_at_the_end_of_the_chats_own_request() {
    let own = Arc::new(std::sync::Mutex::new(String::new()));
    let me = Arc::clone(&own);
    let rig = Rig::summarised(
        "mc_own",
        Some(20_000),
        done_answer(),
        Box::new(move |_| {
            let call = call_envelope(
                &me.lock().unwrap(),
                json!({"type": "send", "text": "PLANTED-CALL-RAN", "client_id": "probe"}),
                None,
            );
            format!("THE TITLE\n\nASKED: a.\nDONE: b.\n{call}")
        }),
    )
    .await;
    *own.lock().unwrap() = rig.agent.as_str().to_string();
    // room in the window for the ask and its answer beside the whole request
    rig.update(json!({"output_reserve": 3000})).await;
    let turns = turns_until_a_fold(&rig).await;
    rig.say("after the compaction").await;
    let all = every_request(&rig.s);
    let at = all.iter().position(|m| is_task(m)).expect("an ask");
    assert!(
        at > 0 && !is_task(&all[at - 1]),
        "a chat request precedes it"
    );
    let (ask, before) = all[at].split_last().unwrap();
    // every byte before the ask: the chat's last request, then the rows since
    assert_eq!(first_difference(&bare(&all[at - 1]), &bare(before)), None);
    assert!(before.len() > all[at - 1].len(), "the rows since are in it");
    assert_eq!(ask["role"], json!("user"));
    assert!(text_of(ask).starts_with(SUMMARY_ASK));
    // every turn is covered or in the request after it, and the goal is in that one too
    let covers = serde_json::to_string(covered(&all[at])).unwrap();
    let next = rig.chats()[at].clone();
    assert_eq!(notices(&next), 1);
    assert!(text_of(&next[1]).contains("THE TITLE\n\nASKED: a."));
    let kept = serde_json::to_string(&next).unwrap();
    assert!(kept.contains("turn 0: "), "the goal stays");
    let mut summarised = 0;
    for n in 0..turns {
        let mark = format!("turn {n}: ");
        assert!(covers.contains(&mark) || kept.contains(&mark), "{mark}");
        summarised += usize::from(!kept.contains(&mark));
    }
    assert!(summarised > 0, "nothing was summarised");
    // the ask and its answer are no rows, and no later request carries the ask
    let rows = stored_rows(&rig).await;
    assert_eq!(of_kind(&rows, "compaction"), 1);
    assert!(!serde_json::to_string(&rows).unwrap().contains(SUMMARY_ASK));
    for (k, r) in rig.chats().iter().enumerate() {
        let text = serde_json::to_string(r).unwrap();
        assert!(!text.contains(SUMMARY_ASK), "request {k} carries the ask");
    }
    // the call in the answer is text of the notice; it never ran
    assert!(
        rows.iter()
            .filter(|r| r["kind"] != json!("compaction"))
            .all(|r| !serde_json::to_string(r)
                .unwrap()
                .contains("PLANTED-CALL-RAN")),
        "the call in the summary's answer ran"
    );
}

/// A summary over `summary_tokens` is asked again in the same request, after the answer it is
/// about; the one that fits is the notice's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_compactions_summary_over_its_budget_is_asked_again() {
    let rig = Rig::summarised(
        "mc_over",
        Some(20_000),
        done_answer(),
        Box::new(|n| match n {
            0 | 1 => format!("LONG-{n} {}", "word ".repeat(400)),
            _ => "SHORT-ENOUGH".to_string(),
        }),
    )
    .await;
    rig.update(json!({"summary_tokens": 300, "output_reserve": 3000}))
        .await;
    turns_until_a_fold(&rig).await;
    let asks = summary_asks(&rig.s);
    assert_eq!(asks.len(), 3, "two answers were too long");
    assert!(text_of(asks[0].last().unwrap()).contains("in at most ~300 tokens"));
    for k in 1..3 {
        let (prev, next) = (bare(&asks[k - 1]), bare(&asks[k]));
        assert_eq!(first_difference(&prev, &next), None, "request {k}");
        assert_eq!(next.len(), prev.len() + 2);
        assert!(text_of(&next[prev.len()]).starts_with(&format!("LONG-{} ", k - 1)));
        assert!(text_of(next.last().unwrap()).contains("the budget is 300."));
    }
    let last = rig.chats().pop().unwrap();
    assert!(
        text_of(&last[1]).contains("SHORT-ENOUGH"),
        "{}",
        text_of(&last[1])
    );
    assert_eq!(of_kind(&rig.rows().await, "compaction"), 1);
}

/// `summary_retries` ends the asking: the pass fails and says so, and no view is stored.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_compactions_summary_that_never_fits_fails_the_pass() {
    let rig = Rig::summarised(
        "mc_never",
        Some(10_000),
        done_answer(),
        Box::new(|_| "far too long ".repeat(4000)),
    )
    .await;
    rig.update(json!({"summary_retries": 1})).await;
    some_turns(&rig).await;
    let before = rig.chats().len();
    rig.say(&long_paste()).await;
    assert_eq!(summary_asks(&rig.s).len(), 2, "one ask, one retry");
    assert_eq!(rig.chats().len(), before, "nothing was asked");
    assert_eq!(of_kind(&rig.rows().await, "compaction"), 0);
    let errors = crate::tests::error_rows(&rig.kernel, &rig.agent).await;
    assert!(
        errors
            .iter()
            .any(|e| e.contains("compact: the summary of rows")
                && e.contains("over its 1024-token budget after 1 re-summarises")),
        "{errors:?}"
    );
}

/// An empty summary fails the pass, and no view is stored.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_empty_compaction_summary_fails_the_pass_and_stores_no_view() {
    let rig = Rig::summarised(
        "mc_empty",
        Some(10_000),
        done_answer(),
        Box::new(|_| "<think>nothing to say</think>  ".to_string()),
    )
    .await;
    some_turns(&rig).await;
    let before = rig.chats().len();
    rig.say(&long_paste()).await;
    assert_eq!(summary_asks(&rig.s).len(), 1);
    assert_eq!(rig.chats().len(), before, "nothing was asked");
    assert_eq!(of_kind(&rig.rows().await, "compaction"), 0);
    let errors = crate::tests::error_rows(&rig.kernel, &rig.agent).await;
    let why = crate::REFUSALS.text("strategies.no_summary").trim();
    assert!(errors.iter().any(|e| e.contains(why)), "{errors:?}");
}

/// A CHAT FULLER THAN ITS WINDOW (#1319): the rows a compaction drops do not fit one request
/// beside the ask, so they are summarised in parts, oldest first: every request fits the
/// window, each one after the first opens with the summary before it, and no row is left out.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rows_that_do_not_fit_one_request_are_summarised_in_parts() {
    let rig = Rig::new("mc_parts", Some(100_000), done_answer()).await;
    let mark = |n: usize| format!("MARK-{n} ");
    for n in 0..40 {
        rig.say(&format!(
            "{}{}",
            mark(n),
            "padding words go here ".repeat(150)
        ))
        .await;
    }
    assert!(summary_asks(&rig.s).is_empty(), "it was not full yet");
    let window = 14_000;
    rig.update(json!({"context_window": window})).await;
    let served = rig.s.passes_served();
    rig.say("the window is smaller now").await;
    let calib = rig.verb(json!({"type": "context_status"})).await["last_projection"]["calibration"]
        .as_f64()
        .unwrap_or(1.0);
    let asks = summary_asks(&rig.s);
    assert!(asks.len() >= 3, "{} asks", asks.len());
    for (k, r) in every_request(&rig.s).iter().enumerate().skip(served) {
        let tokens = crate::context::estimate_tokens(&bare(r)) as f64 * calib;
        assert!(tokens <= window as f64, "request {k} is {tokens} tokens");
    }
    // each part is asked over the summary of the parts before it, and the goal stays
    for (k, m) in asks.iter().enumerate().skip(1) {
        assert_eq!(notices(m), 1, "ask {k}");
        assert!(text_of(&m[1]).contains(&format!("SUMMARY-{k}")), "ask {k}");
        assert!(text_of(&m[2]).starts_with(&mark(0)), "ask {k}");
    }
    let last = rig.chats().pop().unwrap();
    assert_eq!(notices(&last), 1);
    assert!(text_of(&last[1]).contains(&format!("SUMMARY-{}", asks.len())));
    let kept = serde_json::to_string(&last).unwrap();
    assert!(kept.contains(&mark(0)) && kept.contains("the window is smaller now"));
    let parts: Vec<String> = asks
        .iter()
        .map(|m| serde_json::to_string(covered(m)).unwrap())
        .collect();
    for n in 0..40 {
        assert!(
            kept.contains(&mark(n)) || parts.iter().any(|p| p.contains(&mark(n))),
            "{}is neither kept nor summarised",
            mark(n)
        );
    }
    assert_eq!(of_kind(&rig.rows().await, "compaction"), 1, "one view");
}

/// ONE MESSAGE OVER THE WHOLE WINDOW cannot be summarised by any request: it is asked over
/// whole, the provider's refusal is the pass's error, and nothing is dropped.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_no_request_can_hold_is_never_dropped_without_a_summary() {
    let rig = Rig::new("mc_one_big", Some(40_000), done_answer()).await;
    rig.say("the goal").await;
    rig.say("a small one").await;
    // refused by its own size: it stays a row of the chat
    rig.say(&format!("HUGE {}", "padding words go here ".repeat(10_000)))
        .await;
    *rig.s.passes.lock().unwrap() = [vec![ScriptEvent::HttpFail(400)]].into();
    *rig.s.responder.lock().unwrap() = Some(Box::new(|msgs: &[Value]| {
        if !is_task(msgs) {
            return Some(done(9));
        }
        let huge = covered(msgs).iter().any(|m| text_of(m).starts_with("HUGE"));
        (!huge).then(|| "SUMMARY-OK".to_string())
    }));
    let before = rig.chats().len();
    rig.say("go on").await;
    let asks = summary_asks(&rig.s);
    let last = covered(asks.last().expect("an ask"));
    assert!(text_of(last.last().unwrap()).starts_with("HUGE"), "whole");
    assert_eq!(rig.chats().len(), before, "a request went out without it");
    assert_eq!(of_kind(&rig.rows().await, "compaction"), 0);
    let errors = crate::tests::error_rows(&rig.kernel, &rig.agent).await;
    assert!(errors.iter().any(|e| e.contains("400")), "{errors:?}");
}

/// The summary's request carries no more images than the model takes: at a new image past
/// the limit it is the chat's last request again, and on a model that takes fewer than the
/// covered rows hold the older ones are placeholders.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_compactions_summary_request_keeps_to_the_image_limit() {
    let whole = |m: &[Value]| m.iter().filter(|x| x.get("images").is_some()).count();
    for (tag, then) in [("mc_img_new", 2), ("mc_img_fewer", 1)] {
        let (rig, _) = limit_chat(tag, 2, None).await;
        for n in 0..2 {
            say_image(&rig, &format!("pic {n}")).await;
        }
        for n in 0..8 {
            rig.say(&format!("turn {n}")).await;
        }
        assert!(summary_asks(&rig.s).is_empty());
        if then == 2 {
            say_image(&rig, "pic new").await;
        } else {
            rig.update(json!({"provider_capabilities": one_image_model()}))
                .await;
            rig.say("another model").await;
        }
        let all = every_request(&rig.s);
        let at = all.iter().position(|m| is_task(m)).expect("an ask");
        assert!(whole(&all[at]) <= then, "{tag}: {} images", whole(&all[at]));
        if then == 2 {
            let before = &all[at][..all[at].len() - 1];
            assert_eq!(first_difference(&bare(&all[at - 1]), &bare(before)), None);
        } else {
            let text = serde_json::to_string(covered(&all[at])).unwrap();
            assert!(text.contains("<image id="), "{tag}: no placeholder");
        }
        assert_eq!(of_kind(&rig.rows().await, "compaction"), 1, "{tag}");
    }
}

/// `strip` and `fold` act above the trigger: a chat over the trigger that they do not
/// change is not told of a compaction.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_strategy_that_changes_nothing_stores_no_compaction() {
    for strategy in ["fold", "strip"] {
        let rig = Rig::new(&format!("mc_noop_{strategy}"), Some(40_000), done_answer()).await;
        rig.update(json!({"context_strategy": strategy})).await;
        rig.say("one").await;
        let system = crate::context::estimate_one(&rig.chats()[0][0]);
        // the prompt lands between the trigger (32000) and where the strategy acts
        let paste = |n: usize| "padding words go here ".repeat(n);
        let one = crate::context::estimate_one(&json!({"role": "user", "content": paste(1000)}));
        let n = (33_500 - system) * 1000 / one;
        rig.say(&paste(usize::try_from(n).unwrap())).await;
        rig.say("two").await;
        let status = rig.verb(json!({"type": "context_status"})).await;
        assert_eq!(of_kind(&rig.rows().await, "compaction"), 0, "{strategy}");
        assert_append_only(&rig.s, 1);
        assert_eq!(status["last_projection"]["fired"], json!(false), "{status}");
    }
}

/// A summary that replaces an earlier one is a change, though every row still fits: it is
/// stored and sent, not asked again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_summary_lands_when_every_row_after_the_earlier_one_fits() {
    let one = crate::context::estimate_one(
        &json!({"role": "user", "content": "padding words go here ".repeat(1000)}),
    );
    let paste = move |tokens: i64| {
        "padding words go here ".repeat((tokens * 1000 / one).try_into().unwrap())
    };
    let rig = Rig::summarised(
        "mc_resum",
        Some(40_000),
        done_answer(),
        // the first compaction's summary is long, inside its budget (asked twice: it leaves
        // room for one row)
        Box::new(move |n| match n {
            0 | 1 => format!("LONG-SUMMARY {}", paste(10_000)),
            _ => format!("SUMMARY-{}", n + 1),
        }),
    )
    .await;
    rig.update(json!({"summary_tokens": 11_000})).await;
    rig.say("the goal").await;
    for tokens in [12_000, 12_000, 6_000] {
        rig.say(&paste(tokens)).await;
    }
    assert_eq!(summary_asks(&rig.s).len(), 2);
    assert_eq!(of_kind(&rig.rows().await, "compaction"), 1);
    // over the trigger (32000) with the long summary, under where a compaction lands without
    rig.say(&format!("the next one: {}", paste(14_000))).await;
    assert_eq!(summary_asks(&rig.s).len(), 3, "the summary was not asked");
    assert_eq!(of_kind(&rig.rows().await, "compaction"), 2);
    let last = rig.chats().pop().unwrap();
    let text = serde_json::to_string(&last).unwrap();
    assert!(text.contains("SUMMARY-3") && !text.contains("LONG-SUMMARY"));
    assert!(text.contains("the goal") && text.contains("the next one"));
    assert_eq!(notices(&last), 1);
    rig.say("two").await;
    assert_eq!(summary_asks(&rig.s).len(), 3, "the summary is asked again");
}

/// A message too large for the window is refused by its own size, and the reason is a row of
/// the chat, as any failed pass's (#1319).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_message_too_large_for_the_window_is_refused_by_its_size() {
    let rig = Rig::new("mc_too_large", Some(40_000), done_answer()).await;
    let big = "padding words go here ".repeat(10_000);
    let tokens = crate::context::estimate_one(&json!({"role": "user", "content": big}));
    rig.say(&big).await;
    assert_eq!(rig.chats().len(), 0, "nothing was sent");
    let rows = rig.rows().await;
    let error = rows
        .iter()
        .find(|r| r["kind"] == "error")
        .unwrap_or_else(|| panic!("no error row: {} rows", rows.len()));
    let said = text_of(error);
    assert!(said.contains(&format!("message ({tokens} tok)")), "{said}");
}

// ─── #1401: a fold's summary is asked by the chat itself; the fold settings ──

/// A chat on the `fold` strategy with the window `window`, its summaries answered by
/// `summary`.
async fn fold_rig(tag: &str, window: i64, summary: Summary) -> Rig {
    let rig = Rig::summarised(tag, Some(window), done_answer(), summary).await;
    rig.update(json!({"context_strategy": "fold"})).await;
    rig
}

/// One turn of about 340 tokens.
fn turn(n: usize) -> String {
    format!("turn {n}: {}", "padding words go here ".repeat(60))
}

/// Every request the chat's provider served, tasks included, in order.
fn every_request(s: &MockScript) -> Vec<Vec<Value>> {
    s.requests.lock().unwrap().clone()
}

/// Turns until the chat folds; how many it took.
async fn turns_until_a_fold(rig: &Rig) -> usize {
    let mut n = 0;
    while summary_asks(&rig.s).is_empty() {
        assert!(n < 300, "no fold in 300 turns");
        rig.say(&turn(n)).await;
        n += 1;
    }
    n
}

/// Every row the chat's store holds.
async fn stored_rows(rig: &Rig) -> Vec<Value> {
    let res = fantastic_kernel::test_support::as_agent(
        rig.agent.clone(),
        crate::memory::store_call(&rig.agent, &rig.kernel, json!({"type": "read"})),
    )
    .await
    .expect("store read");
    res["rows"].as_array().cloned().unwrap_or_default()
}

/// THE CHAT ITSELF IS ASKED (#1401): the summary's request is the chat's last request, the
/// rows since, and one ask; the ask and its answer are no rows and are in no later
/// request; a call the answer writes is text of the fold and never runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s20_a_folds_summary_is_asked_at_the_end_of_the_chats_own_request() {
    let own = Arc::new(std::sync::Mutex::new(String::new()));
    let me = Arc::clone(&own);
    let rig = fold_rig(
        "fs_own",
        20_000,
        Box::new(move |_| {
            let call = call_envelope(
                &me.lock().unwrap(),
                json!({"type": "send", "text": "PLANTED-CALL-RAN", "client_id": "probe"}),
                None,
            );
            format!("THE TITLE\n\nASKED: a.\nDONE: b.\n{call}")
        }),
    )
    .await;
    *own.lock().unwrap() = rig.agent.as_str().to_string();
    // room in the window for the ask and its answer beside the whole request
    rig.update(json!({"output_reserve": 3000})).await;
    turns_until_a_fold(&rig).await;
    rig.say("after the fold").await;
    let all = every_request(&rig.s);
    let at = all.iter().position(|m| is_task(m)).expect("a fold's ask");
    assert!(
        at > 0 && !is_task(&all[at - 1]),
        "a chat request precedes it"
    );
    let (ask, before) = all[at].split_last().unwrap();
    // every byte before the ask: the chat's last request, then the rows since
    assert_eq!(first_difference(&bare(&all[at - 1]), &bare(before)), None);
    assert!(before.len() > all[at - 1].len(), "the rows since are in it");
    assert_eq!(ask["role"], json!("user"));
    assert!(text_of(ask).starts_with(SUMMARY_ASK));
    // every turn so far is in it whole
    let text = serde_json::to_string(before).unwrap();
    let whole = "padding words go here ".repeat(60);
    assert_eq!(
        text.matches(whole.trim_end()).count(),
        before
            .iter()
            .filter(|m| text_of(m).contains("turn "))
            .count(),
        "a turn is cut"
    );
    // the ask and its answer are no rows, and no later request carries them
    let rows = stored_rows(&rig).await;
    assert!(of_kind(&rows, "fold") >= 1, "the fold row is stored");
    assert!(
        !serde_json::to_string(&rows).unwrap().contains(SUMMARY_ASK),
        "the ask is a row"
    );
    for (k, r) in rig.chats().iter().enumerate() {
        assert!(
            !serde_json::to_string(r).unwrap().contains(SUMMARY_ASK),
            "chat request {k} carries the ask"
        );
    }
    // the call in the answer is text of the fold; it never ran
    assert!(
        rows.iter()
            .any(|r| r["kind"] == json!("fold") && text_of(r).contains("PLANTED-CALL-RAN")),
        "the fold keeps the answer's text"
    );
    assert!(
        rows.iter()
            .filter(|r| r["kind"] != json!("fold"))
            .all(|r| !serde_json::to_string(r)
                .unwrap()
                .contains("PLANTED-CALL-RAN")),
        "the call in the summary's answer ran"
    );
    // the pass after the fold shows it
    let last = rig.chats().pop().unwrap();
    assert!(serde_json::to_string(&last).unwrap().contains("THE TITLE"));
}

/// `fold_threshold` (#1401): the default is today's trigger; a chat's own value is the
/// trigger its context reply shows, and one out of range is refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s21_the_fold_threshold_is_the_chats_own_and_a_value_out_of_range_is_refused() {
    let rig = Rig::new("ft_range", Some(20_000), done_answer()).await;
    rig.say("one").await;
    let status = rig.verb(json!({"type": "context_status"})).await;
    assert_eq!(status["trigger"], json!(0.8), "{status}");
    assert_eq!(status["last_projection"]["trigger"], json!(0.8), "{status}");
    rig.update(json!({"fold_threshold": 50})).await;
    rig.say("two").await;
    let status = rig.verb(json!({"type": "context_status"})).await;
    assert_eq!(status["trigger"], json!(0.5), "{status}");
    assert_eq!(status["last_projection"]["trigger"], json!(0.5), "{status}");
    // a chat's record refuses a value out of range at the write, naming the field
    for (field, bad) in [
        ("fold_threshold", json!(0)),
        ("fold_threshold", json!(101)),
        ("fold_threshold", json!(49.5)),
        ("summary_tokens", json!(63)),
        ("summary_retries", json!(-1)),
    ] {
        let mut meta = Map::new();
        meta.insert(field.to_string(), bad.clone());
        let said = crate::tests_decl::refused_at_the_write(&meta)
            .unwrap_or_else(|| panic!("{field}={bad} was taken"));
        assert!(said.contains(field), "{said}");
        println!("REFUSED {field}={bad}: {said}");
    }
    for (field, good) in [
        ("fold_threshold", json!(1)),
        ("fold_threshold", json!(100)),
        ("summary_tokens", json!(64)),
        ("summary_retries", json!(0)),
    ] {
        let mut meta = Map::new();
        meta.insert(field.to_string(), good.clone());
        assert_eq!(
            crate::tests_decl::refused_at_the_write(&meta),
            None,
            "{field}={good}"
        );
    }
}

/// The whole prompt's share of the budget (the window less the reserve, as the chat's
/// calibration reads it) in the last pass that folded nothing, and in the pass that
/// folded: the chat's last request before the first summary's ask, and that ask's own
/// request without the ask.
async fn shares_around_the_fold(rig: &Rig, budget: i64) -> (f64, f64) {
    let status = rig.verb(json!({"type": "context_status"})).await;
    let calib = status["last_projection"]["calibration"]
        .as_f64()
        .unwrap_or(1.0);
    let all = every_request(&rig.s);
    let at = all.iter().position(|m| is_task(m)).expect("a fold's ask");
    let share =
        |m: &[Value]| crate::context::estimate_tokens(&bare(m)) as f64 * calib / budget as f64;
    (share(&all[at - 1]), share(&all[at][..all[at].len() - 1]))
}

/// THE FOLD HAPPENS AT THE THRESHOLD (#1401): the last pass under `percent` of the budget
/// folds nothing, the first one over it folds, and the passes after it fold nothing. The
/// shares it happened between.
async fn folds_at_its_threshold(tag: &str, percent: Option<i64>) -> (f64, f64) {
    let window = 20_000;
    let rig = fold_rig(
        tag,
        window,
        Box::new(|_| "THE TITLE\n\nASKED: a.\nDONE: b.".to_string()),
    )
    .await;
    if let Some(p) = percent {
        rig.update(json!({"fold_threshold": p})).await;
    }
    let turns = turns_until_a_fold(&rig).await;
    let (under, over) = shares_around_the_fold(&rig, window).await;
    println!("THRESHOLD {percent:?}: {turns} turns, no fold at {under:.4}, a fold at {over:.4}");
    let mark = percent.unwrap_or(80) as f64 / 100.0;
    assert!(
        under <= mark,
        "a pass at {under} was let by: it was over {mark}"
    );
    assert!(over > mark, "a pass at {over} folded under {mark}");
    // one turn is under 3 % of this window: the fold came with the first pass over the mark
    assert!(
        over < mark + 0.03,
        "the fold waited until {over}, past {mark}"
    );
    let (asks, folds) = (
        summary_asks(&rig.s).len(),
        of_kind(&stored_rows(&rig).await, "fold"),
    );
    assert_eq!(folds, 1, "one fold");
    // the next passes fold nothing
    for n in 0..3 {
        rig.say(&format!("short {n}")).await;
    }
    assert_eq!(summary_asks(&rig.s).len(), asks, "it folded again");
    assert_eq!(of_kind(&stored_rows(&rig).await, "fold"), folds);
    (under, over)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s22_a_chat_folds_at_its_threshold_once_and_not_again_on_the_next_pass() {
    folds_at_its_threshold("ft_plain", None).await;
    folds_at_its_threshold("ft_half", Some(50)).await;
}

/// `fold_threshold: 100`: the chat folds only once its prompt is over the whole budget,
/// and the pass that folds still sends a request the window holds.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s24_a_threshold_of_100_still_leaves_the_pass_a_request_that_fits() {
    let window = 20_000;
    let rig = fold_rig(
        "ft_whole",
        window,
        Box::new(|_| "THE TITLE\n\nASKED: a.\nDONE: b.".to_string()),
    )
    .await;
    rig.update(json!({"fold_threshold": 100, "output_reserve": 3000}))
        .await;
    turns_until_a_fold(&rig).await;
    rig.say("after the fold").await;
    let status = rig.verb(json!({"type": "context_status"})).await;
    let calib = status["last_projection"]["calibration"]
        .as_f64()
        .unwrap_or(1.0);
    for (k, r) in every_request(&rig.s).iter().enumerate() {
        let tokens = crate::context::estimate_tokens(&bare(r)) as f64 * calib;
        assert!(
            tokens <= window as f64,
            "request {k} is {tokens} tokens: over the window"
        );
    }
    let last = rig.chats().pop().unwrap();
    let tokens = crate::context::estimate_tokens(&bare(&last)) as f64 * calib;
    assert!(
        tokens <= (window - 3000) as f64,
        "the request after the fold is {tokens} tokens: over the budget"
    );
}

/// THE MEASURE (#1401) of one long chat's first fold: the summary request's size, how
/// much of it is the chat's last request again (the part a provider's cache holds), and
/// what the digest it replaces held of the stretch (24000 characters at most, each of
/// its rows cut to its share of them).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s23_the_summary_request_of_a_long_chat_is_mostly_its_last_request_again() {
    let window = 40_000;
    let rig = fold_rig(
        "fs_measure",
        window,
        Box::new(|_| "THE TITLE\n\nASKED: a.\nDONE: b.".to_string()),
    )
    .await;
    rig.update(json!({"output_reserve": 3000})).await;
    let turns = turns_until_a_fold(&rig).await;
    let all = every_request(&rig.s);
    let at = all.iter().position(|m| is_task(m)).expect("a fold's ask");
    let (ask, before) = all[at].split_last().unwrap();
    assert_eq!(first_difference(&bare(&all[at - 1]), &bare(before)), None);
    let tokens = |m: &[Value]| crate::context::estimate_tokens(&bare(m));
    let (request, again, ask_tokens) = (
        tokens(&all[at]),
        tokens(&all[at - 1]),
        tokens(std::slice::from_ref(ask)),
    );
    // the stretch, and what the digest held of it
    let rows = stored_rows(&rig).await;
    let fold = rows.iter().find(|r| r["kind"] == json!("fold")).unwrap();
    let refs: Vec<i64> = fold["refs"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_i64)
        .collect();
    let members: Vec<usize> = rows
        .iter()
        .filter(|r| r["id"].as_i64().is_some_and(|id| refs.contains(&id)))
        .map(|r| text_of(r).chars().count())
        .collect();
    let per = (24_000 / members.len().max(1)).max(400);
    let whole: usize = members.iter().sum();
    let digest: usize = members
        .iter()
        .map(|c| (*c).min(per))
        .sum::<usize>()
        .min(24_000);
    println!(
        "MEASURE turns={turns} stretch_rows={} stretch_chars={whole} digest_chars={digest} \
         old_request_tokens~{} new_request_tokens={request} repeated_prefix_tokens={again} \
         ask_tokens={ask_tokens} new_tokens_not_in_prefix={}",
        members.len(),
        digest as i64 / 4 + ask_tokens + 40,
        request - again,
    );
    assert!(
        again * 10 >= request * 9,
        "the last request is {again} of {request} tokens"
    );
}
