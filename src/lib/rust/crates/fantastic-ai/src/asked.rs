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
//! - ONE ANSWER. The first answer is taken when it arrives, before its row is stored
//!   ([`take`]); a later one, from another screen say, is refused and never reaches the model.
//! - THE READING. [`open_in`] finds the open ones in rows: a question row with no answer
//!   row after it. The chat reads its history so at boot ([`restore`]) and keeps the result
//!   as its state ([`crate::state::BackendState::asked`]), stepped by its own asks and the
//!   answers it receives; its `inquiries` answers from it. Nothing is stored for it but
//!   the rows themselves, and no other agent holds it. What asks for the questions or
//!   answers one before that reading is done goes on when it is ([`known`]).
//! - THE EVENTS. [`OPENED`] and [`CLOSED`] `{re, asker, holder, source, open}` on the
//!   chat's own inbox: its views read `inquiries` again, the agent list marks the chat.
//! - FOLDS. A fold never takes a row that holds an open question ([`held_rows`]), nor
//!   does a strip or a cut: the model keeps seeing what it asked until it is answered.
//! - THE WAY BACK (#1355). A chat that goes back to an earlier message sets aside what came
//!   after it, the questions it asked there too: a question whose row a way back set aside
//!   is closed ([`Aside`], read from the stored rows, so it holds after a restart).

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use fantastic_kernel::{AgentId, Kernel};
use serde_json::{json, Map, Value};

use crate::declared::Inquiry;
use crate::grammar::Grammar;
use crate::memory::MemResult;
use crate::route::header;
use crate::state::{state_for, BackendState};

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

/// THE WAY BACK, READ FROM THE STORED ROWS (#1355): which rows a way back set aside. A way
/// back is a `context_fold` that took everything from a row to the end of the view: the
/// `view` row stored with the fold (the first one after it) says `why: "context_fold"` and
/// ends with that fold. Its members are set aside, and theirs where a member is a fold. Fed
/// the rows NEWEST FIRST (a fold is stored after its members, its view row after it).
#[derive(Default)]
pub(crate) struct Aside {
    /// The newest `view` row read so far: whether a `context_fold` wrote it, and its last id.
    view: Option<(bool, Option<i64>)>,
    /// The rows set aside, of the ones not read yet.
    ids: HashSet<i64>,
}

impl Aside {
    /// The next row, older than every row given before: whether a way back set it aside.
    pub(crate) fn step(&mut self, row: &Value) -> bool {
        let id = crate::folds::row_id(row);
        let aside = id.is_some_and(|i| self.ids.contains(&i));
        if row.get("kind").and_then(Value::as_str) == Some("view") {
            let last = row
                .get("ids")
                .and_then(Value::as_array)
                .and_then(|a| a.last())
                .and_then(|e| e.get("id"))
                .and_then(Value::as_i64);
            let folded = row.get("why").and_then(Value::as_str) == Some("context_fold");
            self.view = Some((folded, last));
        } else if crate::folds::is_fold(row) {
            let back = matches!(self.view, Some((true, Some(last))) if Some(last) == id);
            if back || aside {
                self.ids.extend(crate::folds::refs_of(row));
            }
        }
        aside
    }
}

/// The ids of the rows of `rows` (oldest first) that a way back set aside ([`Aside`]).
fn set_aside<R: crate::row::AsRow>(rows: &[R]) -> HashSet<i64> {
    let all: Vec<&Value> = crate::row::values(rows).collect();
    let mut aside = Aside::default();
    all.iter()
        .rev()
        .filter(|r| aside.step(r))
        .filter_map(|r| crate::folds::row_id(r))
        .collect()
}

fn re_of(q: &Value) -> i64 {
    q.get("re").and_then(Value::as_i64).unwrap_or_default()
}

/// THE PARSER: the questions `rows` (oldest first) leave open — asked, no answer after, and
/// its row not set aside by a way back.
#[must_use]
pub fn open_in<R: crate::row::AsRow>(rows: &[R], own: &str) -> BTreeMap<i64, Value> {
    let aside = set_aside(rows);
    let mut open = BTreeMap::new();
    for r in crate::row::values(rows) {
        if crate::folds::row_id(r).is_some_and(|id| aside.contains(&id)) {
            continue;
        }
        for q in asks_in(r, own) {
            open.insert(re_of(&q), q);
        }
        for re in answer_in(r, own)
            .into_iter()
            .chain(crate::setup::closed_in(r))
        {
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

/// `inquiries`: the chat's own open questions, once it knows them ([`known`]).
pub(crate) async fn inquiries(agent_id: &AgentId, kernel: &Arc<Kernel>) {
    let settle = crate::steps::deferred(kernel);
    let (k, me) = (Arc::clone(kernel), agent_id.clone());
    known(agent_id, kernel, move || async move {
        settle.reply(json!({"inquiries": held(&k, &me)}));
    })
    .await;
}

/// Whether the chat read its questions from its history, and what goes on once it did.
#[derive(Default)]
pub(crate) struct Known {
    read: bool,
    then: Vec<Box<dyn FnOnce() -> Boxed + Send>>,
}

/// THE CHAT KNOWS ITS QUESTIONS: `next` runs now, or, while the chat boots, as the last step of
/// that boot. Before its boot read them from its history the chat cannot say which are open, nor
/// whether a message answers one.
pub(crate) async fn known<F, Fut>(agent_id: &AgentId, kernel: &Arc<Kernel>, next: F)
where
    F: FnOnce() -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let state = state_for(kernel, agent_id);
    {
        let mut asked = state.asked_read.lock().expect("asked_read poisoned");
        if !asked.read {
            asked
                .then
                .push(Box::new(move || -> Boxed { Box::pin(next()) }));
            return;
        }
    }
    next().await;
}

/// Whether the chat's boot read its questions ([`known`]).
pub(crate) fn has_read(state: &BackendState) -> bool {
    state.asked_read.lock().expect("asked_read poisoned").read
}

/// The boot ended, the questions read or its reading refused: what waited for them goes on.
pub(crate) async fn now_known(agent_id: &AgentId, kernel: &Arc<Kernel>) {
    let then = {
        let state = state_for(kernel, agent_id);
        let mut asked = state.asked_read.lock().expect("asked_read poisoned");
        asked.read = true;
        std::mem::take(&mut asked.then)
    };
    for next in then {
        next().await;
    }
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

/// THE ANSWER landed: the message stored under `re` closes that question, if it is open. A
/// way back that set the question's row aside closes it the same way ([`went_back`]).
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

/// THE QUESTION IS WITHDRAWN with the setup that asked it: closed, and no answer is taken for it.
pub(crate) async fn withdrawn(agent_id: &AgentId, re: i64, kernel: &Arc<Kernel>) {
    let state = state_for(kernel, agent_id);
    state.taken.lock().expect("taken poisoned").insert(re);
    answered(agent_id, re, kernel).await;
}

/// THE CHAT WENT BACK (a `context_fold` is stored): the questions whose rows it set aside are
/// closed, each as an answer closes one. Read from the store by the boot's own reading
/// ([`Aside`]): a question asked meanwhile is not in what was read and stays.
pub(crate) async fn went_back<R, F, Fut>(agent_id: &AgentId, kernel: &Arc<Kernel>, rec: R, next: F)
where
    R: Send + 'static,
    F: FnOnce(R, MemResult<()>) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let done: Done<R> = Box::new(move |rec, r| -> Boxed { Box::pin(next(rec, r)) });
    let read = Read {
        keep: true,
        ..Read::default()
    };
    page(agent_id.clone(), Arc::clone(kernel), None, read, rec, done).await;
}

/// What a message with an `re` is to the chat's questions ([`take`]).
pub(crate) enum Taken {
    /// It answers none of them: a message as any other.
    No,
    /// The first answer: the question is its own.
    First(Answer),
    /// The question has its answer.
    Second,
}

/// The first answer to a question, from its arrival to its stored row. Dropped before the row
/// is stored (the message was refused), the question takes an answer again.
pub(crate) struct Answer {
    state: Arc<BackendState>,
    re: i64,
    stored: bool,
}

impl Answer {
    /// The answer's row is stored: the question closes and stays answered.
    pub(crate) async fn stored(mut self, agent_id: &AgentId, kernel: &Arc<Kernel>) {
        self.stored = true;
        answered(agent_id, self.re, kernel).await;
    }
}

impl Drop for Answer {
    fn drop(&mut self) {
        if !self.stored {
            self.state
                .taken
                .lock()
                .expect("taken poisoned")
                .remove(&self.re);
        }
    }
}

/// Take question `re` for the message that answers it: one message only gets it.
pub(crate) fn take(kernel: &Kernel, agent_id: &AgentId, re: i64) -> Taken {
    let Some(state) = crate::state::existing(kernel, agent_id) else {
        return Taken::No;
    };
    let mut taken = state.taken.lock().expect("taken poisoned");
    if taken.contains(&re) {
        return Taken::Second;
    }
    if !state
        .asked
        .lock()
        .expect("asked poisoned")
        .contains_key(&re)
    {
        return Taken::No;
    }
    taken.insert(re);
    drop(taken);
    Taken::First(Answer {
        state,
        re,
        stored: false,
    })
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
    let state = state_for(kernel, agent_id);
    state.asked_read.lock().expect("asked_read poisoned").read = false;
    state.asked.lock().expect("asked poisoned").clear();
    let done: Done<R> = Box::new(move |rec, r| -> Boxed { Box::pin(next(rec, r)) });
    page(
        agent_id.clone(),
        Arc::clone(kernel),
        None,
        Read::default(),
        rec,
        done,
    )
    .await;
}

type Boxed = std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>;
type Done<R> = Box<dyn FnOnce(R, MemResult<()>) -> Boxed + Send>;

/// What the read of the history found so far: the answers, the questions with one (`closed`)
/// and the ones still open,
/// the rows a way back set aside and the questions asked in them; `keep`: the chat's state
/// stands, and only those questions are closed in it ([`went_back`]).
#[derive(Default)]
struct Read {
    answered: HashSet<i64>,
    closed: Vec<i64>,
    open: BTreeMap<i64, Value>,
    aside: Aside,
    gone: Vec<i64>,
    keep: bool,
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
                let aside = read.aside.step(r);
                read.answered.extend(answer_in(r, me.as_str()));
                read.answered.extend(crate::setup::closed_in(r));
                for q in asks_in(r, me.as_str()) {
                    let re = re_of(&q);
                    if aside {
                        // set aside by a way back (#1355): closed
                        read.gone.push(re);
                    } else if read.answered.contains(&re) {
                        read.closed.push(re);
                    } else {
                        read.open.insert(re, q);
                    }
                }
            }
            match rows.last().and_then(crate::folds::row_id) {
                Some(oldest) if rows.len() as u64 == PAGE => {
                    page(me, k, Some(oldest), read, rec, done).await
                }
                _ if read.keep => {
                    for re in read.gone {
                        answered(&me, re, &k).await;
                    }
                    done(rec, Ok(())).await
                }
                _ => {
                    let open: Vec<i64> = read.open.keys().copied().collect();
                    let state = state_for(&k, &me);
                    state
                        .taken
                        .lock()
                        .expect("taken poisoned")
                        .extend(read.closed);
                    *state.asked.lock().expect("asked poisoned") = read.open;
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

    fn fold_row(id: i64, refs: &[i64]) -> Value {
        json!({"id": id, "kind": "fold", "role": "user", "content": "folded", "refs": refs})
    }

    fn view_row(id: i64, why: &str, ids: &[i64]) -> Value {
        let ids: Vec<Value> = ids.iter().map(|i| json!({"id": i})).collect();
        json!({"id": id, "kind": "view", "why": why, "ids": ids})
    }

    /// #1355: a way back is a `context_fold` whose stored view ends with its fold; the
    /// questions in the rows it set aside are closed, the ones before it stay open.
    #[test]
    fn a_question_whose_row_a_way_back_set_aside_is_closed() {
        let rows = vec![
            asked_row(1, 7),
            json!({"id": 2, "role": "user", "content": "the chosen message"}),
            asked_row(3, 9),
            fold_row(4, &[2, 3]),
            view_row(5, "context_fold", &[1, 4]),
        ];
        let open = open_in(&rows, OWN);
        assert_eq!(
            open.keys().copied().collect::<Vec<_>>(),
            vec![7],
            "asked before the chosen message: open; after it: closed"
        );
        assert_eq!(held_rows(&rows, OWN), HashSet::from([1]));
    }

    /// Only a way back closes: a fold of a middle range (its view does not end with it), and
    /// a fold another strategy wrote (its view row names another `why`), leave the question.
    #[test]
    fn a_middle_fold_and_an_automatic_fold_close_nothing() {
        let middle = vec![
            asked_row(1, 7),
            json!({"id": 2, "role": "user", "content": "later"}),
            fold_row(3, &[1]),
            view_row(4, "context_fold", &[3, 2]),
        ];
        assert_eq!(open_in(&middle, OWN).len(), 1, "a middle range");
        let auto = vec![
            asked_row(1, 7),
            fold_row(2, &[1]),
            view_row(3, "fold", &[2]),
        ];
        assert_eq!(open_in(&auto, OWN).len(), 1, "another strategy's fold");
        // the view row that counts is the one stored with the fold, not a later one
        let later = vec![
            asked_row(1, 7),
            fold_row(2, &[1]),
            view_row(3, "fold", &[2]),
            json!({"id": 4, "role": "user", "content": "more"}),
            fold_row(5, &[4]),
            view_row(6, "context_fold", &[2, 5]),
        ];
        assert_eq!(open_in(&later, OWN).len(), 1, "set aside by no way back");
    }

    /// A second way back over the first, and a fold inside a way back's range: everything
    /// under the way back is set aside.
    #[test]
    fn a_way_back_sets_aside_what_its_members_hold() {
        let rows = vec![
            json!({"id": 1, "role": "user", "content": "the first chosen message"}),
            json!({"id": 2, "role": "user", "content": "the second chosen message"}),
            asked_row(3, 7),
            fold_row(4, &[2, 3]),
            view_row(5, "context_fold", &[1, 4]),
            asked_row(6, 9),
            // a middle fold over the new question, then the second way back over all of it
            fold_row(7, &[6]),
            view_row(8, "context_fold", &[1, 4, 7, 6]),
            fold_row(9, &[1, 4, 7]),
            view_row(10, "context_fold", &[9]),
            asked_row(11, 12),
        ];
        assert_eq!(
            open_in(&rows, OWN).keys().copied().collect::<Vec<_>>(),
            vec![12],
            "only the question asked after the last way back is open"
        );
        let mut aside = Aside::default();
        let set: Vec<i64> = rows
            .iter()
            .rev()
            .filter(|r| aside.step(r))
            .filter_map(crate::folds::row_id)
            .collect();
        assert_eq!(set, vec![7, 6, 4, 3, 2, 1]);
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
