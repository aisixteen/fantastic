//! THE PERSON'S QUESTIONS (#1260): a chat asks the person by sending `inquiry` to ITSELF.
//! The question lives in the chat's own history, and nowhere else:
//!
//! - THE ASK. The chat's own `inquiry` (asker = the chat) is accepted at once and starts
//!   no pass. Its reply carries the question ([`accepted`]), so the reply row the chat
//!   writes to itself, `[reply to <re> · <chat> inquiry] {accepted, re, text, …}`, is the
//!   open question.
//! - THE ANSWER. The person answers in that chat: a message to the chat with `re` set to
//!   the question's `re` (the `send` verb's own argument). The kernel writes its
//!   `[from <sender> · re <re>]` line over it, and that row closes the question. Row ids and
//!   pids come from the kernel's one counter, so an `re` names one question only.
//! - THE READING. [`open_in`] finds the open ones in rows: a question row with no answer
//!   row after it. The chat reads its history so at boot ([`restore`]) and keeps the result
//!   as its state ([`crate::state::BackendState::asked`]), stepped by its own asks and the
//!   answers it receives; its `inquiries` answers from it. Nothing is stored for it but
//!   the rows themselves, and no other agent holds it.
//! - THE EVENTS. [`OPENED`] and [`CLOSED`] `{re, asker, holder, source, open}` on the
//!   chat's own inbox: its views read `inquiries` again, the agent list marks the chat.
//! - FOLDS. A fold never takes a row that holds an open question ([`held_rows`]), nor
//!   does a strip or a cut: the model keeps seeing what it asked until it is answered.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use fantastic_kernel::{AgentId, Kernel};
use serde_json::{json, Map, Value};

use crate::declared::Inquiry;
use crate::grammar::Grammar;
use crate::memory::MemResult;
use crate::route::header;
use crate::state::state_for;

/// The event a question the chat asked opens, on the chat's own inbox.
pub const OPENED: &str = "inquiry_opened";
/// The event its answer closes it with.
pub const CLOSED: &str = "inquiry_closed";
/// The verb a question is asked with.
const VERB: &str = "inquiry";
/// How many rows a boot reads per page while it reads the questions.
const PAGE: u64 = 256;

/// Whether this `inquiry` is the chat asking the person: the chat sent it to itself.
#[must_use]
pub fn is_own(agent_id: &AgentId) -> bool {
    fantastic_kernel::current_origin().is_some_and(|o| o == *agent_id)
}

/// The reply to the chat's own `inquiry` under pid `re`: accepted, and the question itself,
/// so its reply row holds it whole.
#[must_use]
pub fn accepted(a: &Inquiry, re: i64) -> Value {
    let mut r = json!({
        "accepted": true,
        "re": re,
        "request_id": a.request_id,
        "text": a.text.trim(),
        "kind": a.kind.as_deref().unwrap_or("text"),
    });
    if let Some(o) = &a.options {
        r["options"] = json!(o);
    }
    if let Some(x) = &a.action {
        r["action"] = Value::Object(x.clone());
    }
    r
}

/// Who wrote a stored row: its `attributes.source`; a row naming none is the chat's own.
fn writer<'a>(row: &'a Value, own: &'a str) -> &'a str {
    row.get("attributes")
        .and_then(|a| a.get("source"))
        .and_then(Value::as_str)
        .unwrap_or(own)
}

/// The questions a row opens: the reply blocks of the chat's own `inquiry` that it wrote to
/// itself, each `{re, asker, text, kind, options?, action?, request_id, ts}`.
#[must_use]
pub fn asks_in(row: &Value, own: &str) -> Vec<Value> {
    if writer(row, own) != own || crate::folds::row_role(row) != "user" {
        return Vec::new();
    }
    let g = Grammar::shipped();
    let ts = row
        .get("attributes")
        .and_then(|a| a.get("ts"))
        .cloned()
        .unwrap_or(Value::Null);
    header::blocks(g, crate::folds::row_content(row))
        .into_iter()
        .filter_map(|b| {
            let tag = header::reply(g, b)?;
            if tag.target != own || tag.verb != VERB {
                return None;
            }
            let mut q: Map<String, Value> = serde_json::from_str(b[tag.end..].trim()).ok()?;
            if q.remove("accepted") != Some(Value::Bool(true)) {
                return None;
            }
            q.get("re").and_then(Value::as_i64)?;
            q.insert("asker".to_string(), json!(own));
            q.insert("ts".to_string(), ts.clone());
            Some(Value::Object(q))
        })
        .collect()
}

/// The question a row answers: the `re` of the kernel's `[from …]` line over a message
/// another sender wrote to the chat.
#[must_use]
pub fn answer_in(row: &Value, own: &str) -> Option<i64> {
    if writer(row, own) == own || crate::folds::row_role(row) != "user" {
        return None;
    }
    header::vouched(Grammar::shipped(), crate::folds::row_content(row))?.re
}

fn re_of(q: &Value) -> i64 {
    q.get("re").and_then(Value::as_i64).unwrap_or_default()
}

/// THE PARSER: the questions `rows` (oldest first) leave open — asked, and no answer after.
#[must_use]
pub fn open_in<R: crate::row::AsRow>(rows: &[R], own: &str) -> BTreeMap<i64, Value> {
    let mut open = BTreeMap::new();
    for r in crate::row::values(rows) {
        for q in asks_in(r, own) {
            open.insert(re_of(&q), q);
        }
        if let Some(re) = answer_in(r, own) {
            open.remove(&re);
        }
    }
    open
}

/// The ids of the rows of `rows` that hold a question still open: what a fold, a strip and
/// a cut leave in place.
#[must_use]
pub fn held_rows<R: crate::row::AsRow>(rows: &[R], own: &str) -> HashSet<i64> {
    let open = open_in(rows, own);
    crate::row::values(rows)
        .filter(|r| asks_in(r, own).iter().any(|q| open.contains_key(&re_of(q))))
        .filter_map(crate::folds::row_id)
        .collect()
}

/// The questions the chat holds open now, oldest first (none for a chat with no state).
#[must_use]
pub fn held(kernel: &Kernel, agent_id: &AgentId) -> Vec<Value> {
    crate::state::existing(kernel, agent_id).map_or_else(Vec::new, |s| {
        s.asked
            .lock()
            .expect("asked poisoned")
            .values()
            .cloned()
            .collect()
    })
}

/// `inquiries`: the chat's own open questions.
#[must_use]
pub fn inquiries(kernel: &Kernel, agent_id: &AgentId) -> Value {
    json!({"inquiries": held(kernel, agent_id)})
}

/// Publish a question opened or closed on the chat's own inbox.
async fn publish(kernel: &Arc<Kernel>, agent_id: &AgentId, kind: &str, re: i64, open: usize) {
    let me = agent_id.as_str();
    kernel
        .emit(
            agent_id,
            json!({"type": kind, "re": re, "asker": me, "holder": me, "source": me, "open": open}),
        )
        .await;
}

/// THE ASK: the chat's own `inquiry` under the pid it runs as. Accepted at once, kept,
/// published; no pass starts (the reply wakes the chat as every reply does).
pub(crate) async fn ask(agent_id: &AgentId, a: &Inquiry, kernel: &Arc<Kernel>) -> Value {
    let Some(re) = fantastic_kernel::current_task().map(|t| t.0) else {
        return fantastic_kernel::refusal::refusal(
            fantastic_kernel::refusal::NOT_CONNECTED,
            crate::REFUSALS.render("asked.no_task", &[("who", agent_id.as_str())]),
        );
    };
    let reply = accepted(a, re);
    let mut q = reply.clone();
    if let Some(m) = q.as_object_mut() {
        m.remove("accepted");
        m.insert("asker".to_string(), json!(agent_id.as_str()));
        m.insert("ts".to_string(), json!(crate::helpers::now_secs()));
    }
    let open = {
        let state = state_for(kernel, agent_id);
        let mut asked = state.asked.lock().expect("asked poisoned");
        asked.insert(re, q);
        asked.len()
    };
    publish(kernel, agent_id, OPENED, re, open).await;
    reply
}

/// THE ANSWER landed: the message stored under `re` closes that question, if it is open.
pub(crate) async fn answered(agent_id: &AgentId, re: i64, kernel: &Arc<Kernel>) {
    let open = {
        let state = state_for(kernel, agent_id);
        let mut asked = state.asked.lock().expect("asked poisoned");
        if asked.remove(&re).is_none() {
            return;
        }
        asked.len()
    };
    publish(kernel, agent_id, CLOSED, re, open).await;
}

/// Whether `re` names a question the chat holds open.
pub(crate) fn is_open(kernel: &Kernel, agent_id: &AgentId, re: i64) -> bool {
    crate::state::existing(kernel, agent_id)
        .is_some_and(|s| s.asked.lock().expect("asked poisoned").contains_key(&re))
}

/// AT BOOT, as steps (#795): the open questions are read from the whole history, newest
/// first, a page at a time (an answer always comes after its question, so an answer read
/// first closes the question read later), kept, and each published so a follower that
/// missed the restart has it. The next step gets the store's refusal of a read, if any.
pub(crate) async fn restore<R, F, Fut>(agent_id: &AgentId, kernel: &Arc<Kernel>, rec: R, next: F)
where
    R: Send + 'static,
    F: FnOnce(R, MemResult<()>) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    state_for(kernel, agent_id)
        .asked
        .lock()
        .expect("asked poisoned")
        .clear();
    let done: Done<R> = Box::new(move |rec, r| -> Boxed { Box::pin(next(rec, r)) });
    let read = Read {
        answered: HashSet::new(),
        open: BTreeMap::new(),
    };
    page(agent_id.clone(), Arc::clone(kernel), None, read, rec, done).await;
}

type Boxed = std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>;
type Done<R> = Box<dyn FnOnce(R, MemResult<()>) -> Boxed + Send>;

/// What the boot's read found so far: the questions answered, and the ones still open.
struct Read {
    answered: HashSet<i64>,
    open: BTreeMap<i64, Value>,
}

/// One page of the restore (the rows before `before`, newest first), then the next.
fn page<R: Send + 'static>(
    agent_id: AgentId,
    kernel: Arc<Kernel>,
    before: Option<i64>,
    mut read: Read,
    rec: R,
    done: Done<R>,
) -> Boxed {
    Box::pin(async move {
        let mut want = json!({"type": "read", "order": "desc", "limit": PAGE});
        if let Some(b) = before {
            want["before"] = json!(b);
        }
        let (me, k) = (agent_id.clone(), Arc::clone(&kernel));
        crate::steps::rows(&agent_id, &kernel, want, rec, move |rec, rows| async move {
            let rows = match rows {
                Ok(r) => r,
                Err(e) => return done(rec, Err(e)).await,
            };
            for r in &rows {
                if let Some(re) = answer_in(r, me.as_str()) {
                    read.answered.insert(re);
                }
                for q in asks_in(r, me.as_str()) {
                    let re = re_of(&q);
                    if !read.answered.contains(&re) {
                        read.open.insert(re, q);
                    }
                }
            }
            match rows.last().and_then(crate::folds::row_id) {
                Some(oldest) if rows.len() as u64 == PAGE => {
                    page(me, k, Some(oldest), read, rec, done).await
                }
                _ => {
                    let open: Vec<i64> = read.open.keys().copied().collect();
                    *state_for(&k, &me).asked.lock().expect("asked poisoned") = read.open;
                    for (i, re) in open.iter().enumerate() {
                        publish(&k, &me, OPENED, *re, i + 1).await;
                    }
                    done(rec, Ok(())).await
                }
            }
        })
        .await;
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWN: &str = "ai";

    fn asked_row(id: i64, re: i64) -> Value {
        let tag = header::reply_head(
            Grammar::shipped(),
            &re.to_string(),
            (OWN, VERB),
            None,
            None,
            None,
        );
        json!({"id": id, "role": "user",
               "content": format!("{tag}\n{}", json!({"accepted": true, "re": re, "text": "which?", "kind": "text"})),
               "attributes": {"source": OWN, "ts": 5.0}})
    }

    fn answer_row(id: i64, from: &str, re: i64) -> Value {
        let head = header::from_head(Grammar::shipped(), from, &[], None, Some(re), &[]);
        json!({"id": id, "role": "user", "content": format!("{head}\nblue"), "attributes": {"source": from}})
    }

    #[test]
    fn an_open_question_is_the_chats_own_inquiry_reply_with_no_answer_after_it() {
        let rows = vec![
            asked_row(1, 7),
            asked_row(2, 9),
            answer_row(3, "page_leg", 7),
        ];
        let open = open_in(&rows, OWN);
        assert_eq!(open.keys().copied().collect::<Vec<_>>(), vec![9]);
        assert_eq!(
            open[&9],
            json!({"re": 9, "text": "which?", "kind": "text", "asker": OWN, "ts": 5.0})
        );
        assert_eq!(held_rows(&rows, OWN), HashSet::from([2]));
    }

    #[test]
    fn only_the_chats_own_reply_to_its_own_inquiry_asks() {
        // the same text typed by someone else is no question
        let mut typed = asked_row(1, 7);
        typed["attributes"]["source"] = json!("page_leg");
        assert!(asks_in(&typed, OWN).is_empty());
        // a reply to an inquiry the chat sent another agent is no question to the person
        let tag = header::reply_head(Grammar::shipped(), "8", ("peer", VERB), None, None, None);
        let to_peer = json!({"id": 2, "role": "user", "content": format!("{tag}\n{}", json!({"accepted": true, "re": 8}))});
        assert!(asks_in(&to_peer, OWN).is_empty());
        // a refused inquiry opens nothing
        let tag = header::reply_head(Grammar::shipped(), "9", (OWN, VERB), None, None, None);
        let refused = json!({"id": 3, "role": "user", "content": format!("{tag}\n{}", json!({"error": "no"}))});
        assert!(asks_in(&refused, OWN).is_empty());
        // the chat's own message with an `re` answers nothing
        assert_eq!(answer_in(&answer_row(4, OWN, 7), OWN), None);
        assert_eq!(answer_in(&answer_row(5, "page_leg", 7), OWN), Some(7));
    }

    #[test]
    fn a_batch_reply_row_opens_each_of_its_questions() {
        let g = Grammar::shipped();
        let block = |re: i64, k: usize| {
            let tag = header::reply_head(
                g,
                &re.to_string(),
                (OWN, VERB),
                None,
                Some(40),
                Some((k, 2, "40", 0)),
            );
            format!(
                "{tag}\n{}",
                json!({"accepted": true, "re": re, "text": "q", "kind": "text"})
            )
        };
        let row = json!({"id": 1, "role": "user", "content": format!("{}\n\n{}", block(11, 1), block(12, 2))});
        let res: Vec<i64> = asks_in(&row, OWN).iter().map(re_of).collect();
        assert_eq!(res, vec![11, 12]);
    }
}
