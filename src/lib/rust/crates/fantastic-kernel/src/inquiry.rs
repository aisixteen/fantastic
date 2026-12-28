//! The shapes of an inquiry: an agent asks the person, the person answers later.
//! Declared once here, with the ONE implementation that holds them: an agent whose
//! record declares [`OPEN_FIELD`] (`Option<Vec<Held>>`) and whose bundle lists the
//! verbs `inquiry`, `inquiries` and `answer_inquiry` (the structs below) calls
//! [`ask`], [`list`] and [`answer`]. The open list lives on the agent's own record,
//! written through the kernel's ordinary meta update, so it survives a restart.
//!
//! WHO ANSWERED. Every frame of a page runs as the page's wire leg, so an answer from a
//! person's page has an origin like any agent's. The transport notes which of its hand-ins
//! came from which agent's own page ([`from_page`]), and a holder that takes answers from
//! a person only asks for it ([`answering_page`]).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::refusal::{self, refusal};
use crate::{AgentId, Asker, Item, Kernel, Outcome, TaskId};

/// The shapes a question takes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// Free text (the default).
    #[default]
    Text,
    /// One option.
    Single,
    /// Several options.
    Multi,
    /// Yes or no.
    Confirm,
}

/// Ask the person. ACCEPTED at once ({accepted, re, request_id, open}) and held; the answer arrives LATER as `[reply to <re> · <this agent's id> inquiry]` on your thread. Nothing suspends: keep working, or await.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Inquiry {
    /// The question.
    #[schemars(length(min = 1), regex(pattern = "\\S"))]
    pub text: String,
    /// The shape of the question.
    #[serde(default)]
    pub kind: Kind,
    /// The choices offered for `single` and `multi`.
    #[schemars(length(min = 1))]
    pub options: Option<Vec<String>>,
    /// Names this inquiry in the answer.
    pub request_id: Option<String>,
    /// The client the answer is addressed to.
    #[schemars(schema_with = "client_id")]
    pub reply_client_id: String,
}

/// The schema of a client id: text with a character that is not whitespace.
pub fn client_id(_gen: &mut schemars::gen::SchemaGenerator) -> schemars::schema::Schema {
    serde_json::from_value(json!({
        "type": "string",
        "pattern": r"[^\s\x1c-\x1f]"
    }))
    .expect("a client id schema")
}

/// The open questions, oldest first. Returns {inquiries:[{re, asker, text, kind, options, request_id, reply_client_id, ts}]}.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Inquiries {
    /// Only this asker's questions.
    #[schemars(length(min = 1))]
    pub asker: Option<String>,
}

/// The person's answer: words, a list of picks, or yes / no.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Answer {
    /// Words.
    Words(#[schemars(length(min = 1), regex(pattern = "\\S"))] String),
    /// A list of picks.
    Picks(#[schemars(length(min = 1))] Vec<String>),
    /// Yes (`true`) or no.
    Flag(bool),
}

impl Answer {
    /// The answer as the asker reads it: words, a list joined, a yes / no.
    #[must_use]
    pub fn text(&self) -> String {
        match self {
            Answer::Words(s) => s.trim().to_string(),
            Answer::Picks(a) => a.join(", "),
            Answer::Flag(b) => if *b { "yes" } else { "no" }.to_string(),
        }
    }
}

/// The person's answer, sent to the asker under the inquiry's pid; then the question is closed. Returns {answered, asker}.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AnswerInquiry {
    /// The inquiry's pid.
    pub re: i64,
    /// The answer.
    pub answer: Answer,
}

/// One open question, as an agent holds it and as `inquiries` lists it.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Held {
    /// The pid the inquiry runs under: the handle the answer goes back under.
    pub re: i64,
    /// Who asked.
    pub asker: Option<String>,
    /// The question.
    pub text: String,
    /// The shape of the question.
    pub kind: Kind,
    /// The choices.
    pub options: Option<Vec<String>>,
    /// Names the inquiry in the answer.
    pub request_id: Option<String>,
    /// The client the answer is addressed to.
    pub reply_client_id: String,
    /// Epoch seconds the question was held.
    pub ts: f64,
}

/// The record field holding the open inquiries.
pub const OPEN_FIELD: &str = "open_inquiries";

/// Serialises read-modify-write of every open list (never held across an await).
static HELD: Mutex<()> = Mutex::new(());

/// The open inquiries on the agent's record; a stored list that is not a list of
/// questions is refused, never dropped.
fn open(kernel: &Arc<Kernel>, who: &AgentId) -> Result<Vec<Held>, Value> {
    let stored = kernel
        .agents
        .get(who)
        .map(|e| e.meta.read().expect("meta poisoned").clone())
        .and_then(|m| m.get(OPEN_FIELD).cloned());
    let Some(v) = stored else {
        return Ok(Vec::new());
    };
    serde_json::from_value(v).map_err(|e| {
        let mut r = refusal(
            refusal::BAD_ARG,
            refusal::text(
                "inquiry.malformed",
                &[
                    ("who", &who.to_string()),
                    ("field", OPEN_FIELD),
                    ("e", &e.to_string()),
                ],
            ),
        );
        refusal::with(&mut r, "arg", json!(OPEN_FIELD));
        r
    })
}

/// Write the list back through the kernel's meta update (which the record writer persists).
fn store(kernel: &Arc<Kernel>, who: &AgentId, list: &[Held]) {
    let mut patch = Map::new();
    patch.insert(OPEN_FIELD.to_string(), json!(list));
    kernel.update(who, patch);
}

/// How many are open — for the agent's reflect (the refusal itself when the stored list is malformed).
#[must_use]
pub fn open_count(kernel: &Arc<Kernel>, who: &AgentId) -> Value {
    open(kernel, who).map_or_else(|e| e, |l| json!(l.len()))
}

/// WHAT CHANGED, PUBLISHED: `inquiry_opened` / `inquiry_closed {re, asker, holder}` on
/// the holder's own inbox (its view-models re-read `inquiries`), and the same event
/// on the asker's inbox — kernel bookkeeping, like `agent_created` on a parent's: the
/// asker's views show its "asks you" from it. A remote asker (another kernel) has no
/// inbox here.
async fn publish(kernel: &Arc<Kernel>, who: &AgentId, kind: &str, re: i64, asker: Option<&str>) {
    let ev = json!({"type": kind, "re": re, "asker": asker, "holder": who.as_str()});
    kernel.emit(who, ev.clone()).await;
    let Some(asker) = asker.filter(|a| *a != who.as_str()) else {
        return;
    };
    let Some(target) = kernel
        .agents
        .get(&AgentId::from(asker))
        .map(|e| Arc::clone(&e))
    else {
        return;
    };
    kernel
        .fanout(
            &target,
            "emit",
            &crate::inbox::InboxItem::text(ev),
            Some(who),
        )
        .await;
}

/// `inquiry`: held as open; the pid it runs under is its `re`.
pub async fn ask(who: &AgentId, a: Inquiry, kernel: &Arc<Kernel>) -> Value {
    ask_for(who, Asker::current().as_ref(), a, kernel).await
}

/// [`ask`] from a later step of a verb, for the asker its dispatch captured: a step runs
/// with no origin of its own.
pub async fn ask_for(
    who: &AgentId,
    asker: Option<&Asker>,
    a: Inquiry,
    kernel: &Arc<Kernel>,
) -> Value {
    let Some(re) = crate::current_task().map(|t| t.0) else {
        return refusal(
            refusal::NOT_CONNECTED,
            refusal::text("inquiry.no_task", &[("who", &who.to_string())]),
        );
    };
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64());
    let request_id = a.request_id.clone();
    let held = Held {
        re,
        asker: asker.and_then(Asker::id).map(|o| o.0.clone()),
        text: a.text.trim().to_string(),
        kind: a.kind,
        options: a.options,
        request_id: a.request_id,
        reply_client_id: a.reply_client_id,
        ts,
    };
    let asker = held.asker.clone();
    let n = {
        let _g = HELD.lock().expect("inquiries poisoned");
        let mut list = match open(kernel, who) {
            Ok(l) => l,
            Err(e) => return e,
        };
        list.push(held);
        store(kernel, who, &list);
        list.len()
    };
    publish(kernel, who, "inquiry_opened", re, asker.as_deref()).await;
    json!({"accepted": true, "re": re, "request_id": request_id, "open": n})
}

/// `inquiries`: the open ones, oldest first.
pub fn list(who: &AgentId, a: &Inquiries, kernel: &Arc<Kernel>) -> Value {
    let _g = HELD.lock().expect("inquiries poisoned");
    let held = match open(kernel, who) {
        Ok(l) => l,
        Err(e) => return e,
    };
    let mine: Vec<Held> = held
        .into_iter()
        .filter(|q| {
            a.asker
                .as_deref()
                .is_none_or(|w| q.asker.as_deref() == Some(w))
        })
        .collect();
    json!({"inquiries": mine})
}

/// Question `re` off the open list, with its place there; one that is not open is refused.
fn take(kernel: &Arc<Kernel>, who: &AgentId, re: i64) -> Result<(usize, Held), Value> {
    let _g = HELD.lock().expect("inquiries poisoned");
    let mut list = open(kernel, who)?;
    let Some(at) = list.iter().position(|q| q.re == re) else {
        let mut r = refusal(
            refusal::NOT_FOUND,
            refusal::text(
                "answer_inquiry.not_open",
                &[("who", &who.to_string()), ("re", &re.to_string())],
            ),
        );
        refusal::with(&mut r, "arg", json!("re"));
        return Err(r);
    };
    let q = list.remove(at);
    store(kernel, who, &list);
    Ok((at, q))
}

/// Question `re` closed with no message to its asker: the holder's own call to it says
/// the rest. One that is not open is refused.
pub async fn close(who: &AgentId, re: i64, kernel: &Arc<Kernel>) -> Result<Held, Value> {
    let (_, q) = take(kernel, who, re)?;
    publish(kernel, who, "inquiry_closed", re, q.asker.as_deref()).await;
    Ok(q)
}

/// `answer_inquiry`: the answer to the asker under the inquiry's pid; closed. The
/// answer goes as `[reply to <re> · <agent id> inquiry]`, the shape every asker settles by.
///
/// ASYNC (#795): the answer is a `send` to the asker, a call; `answer_inquiry` DEFERS
/// and that call's settle settles it — `{answered, asker}`, or, when the answer did not
/// reach the asker, the question open again and the refusal saying so. Nothing waits.
/// Returns `Value::Null` once deferred, or the refusal of an answer that cannot go.
pub async fn answer(who: &AgentId, a: AnswerInquiry, kernel: &Arc<Kernel>) -> Value {
    let re = a.re;
    let text = a.answer.text();
    let (at, q) = match take(kernel, who, re) {
        Ok(taken) => taken,
        Err(r) => return r,
    };
    let Some(asker) = q.asker.clone() else {
        reopen(kernel, who, at, q);
        return refusal(
            refusal::NOT_FOUND,
            refusal::text("answer_inquiry.no_asker", &[("who", &who.to_string())]),
        );
    };
    let rid = q.request_id.as_deref().unwrap_or("");
    let body = refusal::text(
        "answer_inquiry.reply",
        &[
            ("re", &re.to_string()),
            ("who", who.as_str()),
            (
                "answer",
                &json!({"answer": text, "request_id": rid}).to_string(),
            ),
        ],
    );
    let d = match kernel.defer() {
        Ok(d) => d,
        Err(refused) => {
            reopen(kernel, who, at, q);
            return refused;
        }
    };
    let item = Item::new(
        AgentId::from(asker.as_str()),
        json!({"type": "send", "text": body, "client_id": q.reply_client_id}),
    );
    let (k, me) = (Arc::clone(kernel), who.clone());
    let slot = Arc::new(std::sync::Mutex::new(Some((k, me, at, q))));
    let held = Arc::clone(&slot);
    let settled = move |out: crate::outcome::Outcome,
                        k: Arc<Kernel>,
                        me: AgentId,
                        at: usize,
                        q: Held| async move {
        let asker = q.asker.clone().unwrap_or_default();
        let reply = match out.result.get("error").and_then(Value::as_str) {
            // the answer did not reach the asker: the question stays open
            Some(e) => {
                let e = e.to_string();
                reopen(&k, &me, at, q);
                refusal(
                    refusal::TRANSPORT_ERROR,
                    refusal::text(
                        "answer_inquiry.undelivered",
                        &[("me", &me.to_string()), ("asker", &asker), ("e", &e)],
                    ),
                )
            }
            None => {
                publish(&k, &me, "inquiry_closed", re, Some(asker.as_str())).await;
                json!({"answered": re, "asker": asker})
            }
        };
        let status = if crate::refusal::is_refused(&reply) {
            crate::outcome::Status::Errored
        } else {
            crate::outcome::Status::Completed
        };
        k.settle_deferred(
            d.pid(),
            crate::outcome::Outcome::new(Some(d.pid()), status, reply),
        );
    };
    let ack = Arc::clone(kernel)
        .call(item, move |out| async move {
            let taken = held.lock().expect("inquiry answer poisoned").take();
            if let Some((k, me, at, q)) = taken {
                settled(out, k, me, at, q).await;
            }
        })
        .await;
    if ack.status != crate::outcome::Status::Accepted {
        let taken = slot.lock().expect("inquiry answer poisoned").take();
        if let Some((k, me, at, q)) = taken {
            settled(ack, k, me, at, q).await;
        }
    }
    Value::Null
}

/// An answer that did not reach its asker: the question back where it was, open.
fn reopen(kernel: &Arc<Kernel>, who: &AgentId, at: usize, q: Held) {
    let _g = HELD.lock().expect("inquiries poisoned");
    if let Ok(mut list) = open(kernel, who) {
        list.insert(at.min(list.len()), q);
        store(kernel, who, &list);
    }
}

/// The live hand-ins that came from a page, by their execution: the agent each page was
/// opened on. Kept on the kernel in RAM and never on a record, so no call can write it.
#[derive(Default)]
struct PageAnswers(tokio::sync::Mutex<HashMap<TaskId, AgentId>>);

fn page_answers(kernel: &Kernel) -> Arc<PageAnswers> {
    kernel.extension::<PageAnswers>("inquiry.page_answers")
}

/// THE TRANSPORT'S NOTE that the frame `launch` hands to its leg came from the page opened
/// on `page`. `launch` is that one hand-in and returns its ack; an accepted one is noted
/// under the leg execution it started. For a transport's loop only: a kernel's connection
/// is no page, and neither is an agent that drives a leg with its own call.
///
/// The notes are locked from before the launch until the ack is noted, so the handler the
/// frame reaches never looks ([`answering_page`]) before the note is there.
pub async fn from_page(
    kernel: &Arc<Kernel>,
    page: &AgentId,
    launch: impl std::future::Future<Output = Outcome>,
) -> Outcome {
    let notes = page_answers(kernel);
    let mut held = notes.0.lock().await;
    let ack = launch.await;
    held.retain(|t, _| kernel.tasks.contains(t));
    if let (crate::Status::Accepted, Some(pid)) = (ack.status, ack.pid) {
        held.insert(pid, page.clone());
    }
    ack
}

/// The agent whose own page made the running call, or `None`: the call was made by an
/// agent, by a connected kernel or over another wire. Only the call the page itself sent
/// counts, never one made further down by an agent the page called.
pub async fn answering_page(kernel: &Arc<Kernel>) -> Option<AgentId> {
    // the running call, then the leg's hand-in that made it
    let hand_in = *kernel.tasks.carriers(crate::current_task()).get(1)?;
    let notes = page_answers(kernel);
    let held = notes.0.lock().await;
    held.get(&hand_in).cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_reads_as_words_a_joined_list_or_yes_no() {
        assert_eq!(Answer::Words("  go ahead \n".into()).text(), "go ahead");
        assert_eq!(Answer::Picks(vec!["a".into(), "b".into()]).text(), "a, b");
        assert_eq!(Answer::Flag(true).text(), "yes");
        assert_eq!(Answer::Flag(false).text(), "no");
    }

    #[test]
    fn answers_parse_by_their_json_shape() {
        let words: Answer = serde_json::from_value(json!("hi")).unwrap();
        assert_eq!(words.text(), "hi");
        let picks: Answer = serde_json::from_value(json!(["x", "y"])).unwrap();
        assert_eq!(picks.text(), "x, y");
        let flag: Answer = serde_json::from_value(json!(false)).unwrap();
        assert_eq!(flag.text(), "no");
    }

    #[test]
    fn a_client_id_schema_wants_a_non_blank_string() {
        let mut gen = schemars::gen::SchemaGenerator::default();
        let v = serde_json::to_value(client_id(&mut gen)).unwrap();
        assert_eq!(v["type"], "string");
        assert_eq!(v["pattern"], r"[^\s\x1c-\x1f]");
    }

    fn holder(k: &Arc<Kernel>, id: &str) -> AgentId {
        let a = crate::agent::Agent::new(
            id.into(),
            None,
            None,
            Map::new(),
            std::env::temp_dir().join(id),
            true,
        );
        k.register(a);
        AgentId::from(id)
    }

    #[test]
    fn nothing_is_open_on_a_fresh_agent() {
        let k = Arc::new(Kernel::new());
        let who = holder(&k, "inq_fresh");
        assert_eq!(open_count(&k, &who), json!(0));
        let r = list(&who, &Inquiries { asker: None }, &k);
        assert_eq!(r["inquiries"], json!([]));
    }

    #[test]
    fn a_malformed_open_list_is_refused_not_dropped() {
        let k = Arc::new(Kernel::new());
        let who = holder(&k, "inq_bad");
        let mut patch = Map::new();
        patch.insert(OPEN_FIELD.to_string(), json!("not a list"));
        k.update(&who, patch);
        assert_eq!(open_count(&k, &who)["reason"], refusal::BAD_ARG);
        let r = list(&who, &Inquiries { asker: None }, &k);
        assert_eq!(r["reason"], refusal::BAD_ARG);
    }

    #[tokio::test]
    async fn an_inquiry_is_held_listed_and_filtered_by_asker() {
        let k = Arc::new(Kernel::new());
        let who = holder(&k, "inq_holder");
        let a: Inquiry = serde_json::from_value(json!({
            "text": "  which one?  ",
            "reply_client_id": "c1",
            "request_id": "r1"
        }))
        .unwrap();
        let held = crate::CURRENT_TASK
            .scope(crate::TaskId(7), ask(&who, a, &k))
            .await;
        assert_eq!(held["accepted"], json!(true));
        assert_eq!(held["re"], json!(7));
        assert_eq!(held["request_id"], json!("r1"));
        assert_eq!(held["open"], json!(1));
        assert_eq!(open_count(&k, &who), json!(1));
        let all = list(&who, &Inquiries { asker: None }, &k);
        assert_eq!(all["inquiries"][0]["text"], json!("which one?"));
        let none = list(
            &who,
            &Inquiries {
                asker: Some("someone_else".into()),
            },
            &k,
        );
        assert_eq!(none["inquiries"], json!([]));
    }

    #[tokio::test]
    async fn an_inquiry_outside_a_task_is_refused() {
        let k = Arc::new(Kernel::new());
        let who = holder(&k, "inq_no_task");
        let a: Inquiry =
            serde_json::from_value(json!({"text": "hi", "reply_client_id": "c"})).unwrap();
        let r = ask(&who, a, &k).await;
        assert_eq!(r["reason"], refusal::NOT_CONNECTED);
        assert_eq!(open_count(&k, &who), json!(0));
    }

    #[tokio::test]
    async fn answering_a_question_that_is_not_open_is_refused() {
        let k = Arc::new(Kernel::new());
        let who = holder(&k, "inq_answer");
        let a = AnswerInquiry {
            re: 99,
            answer: Answer::Flag(true),
        };
        let r = answer(&who, a, &k).await;
        assert_eq!(r["reason"], refusal::NOT_FOUND);
        assert_eq!(r["arg"], json!("re"));
    }

    /// `who`'s open list, as its record holds it.
    fn stored(k: &Arc<Kernel>, who: &AgentId) -> Value {
        let agent = k.resolve_target(who.as_str()).unwrap();
        let meta = agent.meta.read().unwrap();
        meta.get(OPEN_FIELD).cloned().unwrap_or(Value::Null)
    }

    /// `asker` (`None`: the operator) asks `who` under the pid `re`.
    async fn asked(k: &Arc<Kernel>, who: &AgentId, asker: Option<&str>, re: i64) -> Value {
        let a: Inquiry = serde_json::from_value(json!({
            "text": format!("question {re}"),
            "reply_client_id": "c1",
        }))
        .unwrap();
        crate::send::CURRENT_ORIGIN
            .scope(
                asker.map(AgentId::from),
                crate::CURRENT_TASK.scope(crate::TaskId(re), ask(who, a, k)),
            )
            .await
    }

    fn yes(re: i64) -> AnswerInquiry {
        AnswerInquiry {
            re,
            answer: Answer::Flag(true),
        }
    }

    #[tokio::test]
    async fn a_malformed_open_list_takes_no_question_and_no_answer_and_stays_as_it_is() {
        let k = Arc::new(Kernel::new());
        let who = holder(&k, "inq_bad_list");
        let mut patch = Map::new();
        patch.insert(OPEN_FIELD.to_string(), json!([{"re": "seven"}]));
        k.update(&who, patch);
        for refused in [
            asked(&k, &who, Some("boss"), 7).await,
            answer(&who, yes(7), &k).await,
            close(&who, 7, &k).await.unwrap_err(),
        ] {
            assert_eq!(refused["reason"], refusal::BAD_ARG, "{refused}");
            assert_eq!(refused["arg"], OPEN_FIELD, "{refused}");
        }
        assert_eq!(stored(&k, &who), json!([{"re": "seven"}]));
    }

    #[tokio::test]
    async fn an_answer_that_cannot_go_now_leaves_its_question_open_in_its_place() {
        let k = Arc::new(Kernel::new());
        let who = holder(&k, "inq_no_dispatch");
        for re in [7, 8] {
            assert_eq!(asked(&k, &who, Some("boss"), re).await["re"], re);
        }
        let before = stored(&k, &who);
        // no dispatch runs here, so the answer's own settle has nothing to wait in
        let r = answer(&who, yes(7), &k).await;
        assert_eq!(r["reason"], refusal::BAD_ARG, "{r}");
        assert_eq!(
            r["error"],
            "defer: only a running dispatch can defer its settle"
        );
        assert_eq!(stored(&k, &who), before);
    }

    #[tokio::test]
    async fn a_question_the_operator_asked_has_no_agent_to_answer_and_stays_open() {
        let k = Arc::new(Kernel::new());
        let who = holder(&k, "inq_operator");
        for (asker, re) in [(Some("boss"), 6), (None, 7), (Some("boss"), 8)] {
            assert_eq!(asked(&k, &who, asker, re).await["re"], re);
        }
        let before = stored(&k, &who);
        let r = answer(&who, yes(7), &k).await;
        assert_eq!(r["reason"], refusal::NOT_FOUND);
        assert_eq!(
            r["error"],
            "inq_operator: answer_inquiry: the inquiry has no asker to answer"
        );
        assert_eq!(
            stored(&k, &who),
            before,
            "refused: still open, in its place"
        );
    }

    crate::stand_in_verbs!(party_verbs {
        AnswerV "answer_inquiry" { re: i64, answer: String },
        SendV "send" { text: String, client_id: Option<String> },
    });

    /// Holds questions and takes answers; the one named `deaf` refuses every answer.
    struct Party;

    #[async_trait::async_trait]
    impl crate::Handler for Party {
        type Call = party_verbs::Call;
        fn name(&self) -> &str {
            "party"
        }
        fn man(&self) -> &'static str {
            "A test stand-in."
        }
        fn verbs(&self) -> &'static [crate::Verb] {
            party_verbs::VERBS
        }
        fn record(&self) -> &'static crate::RecordDecl {
            crate::fixture_record!()
        }
        async fn handle(
            &self,
            id: &AgentId,
            call: Self::Call,
            k: &Arc<Kernel>,
        ) -> Result<crate::Reply, crate::BundleError> {
            Ok(match call {
                party_verbs::Call::AnswerV(a) => {
                    let a = AnswerInquiry {
                        re: a.re,
                        answer: Answer::Words(a.answer),
                    };
                    Some(answer(id, a, k).await).filter(|r| !r.is_null())
                }
                party_verbs::Call::SendV(a) if id.as_str() == "deaf" => {
                    Some(json!({"error": format!("not now: {}", a.text.len())}))
                }
                party_verbs::Call::SendV(a) => {
                    k.extension::<Mutex<Vec<String>>>("party.heard")
                        .lock()
                        .unwrap()
                        .push(a.text);
                    Some(json!({"ok": true}))
                }
                party_verbs::Call::Reflect(_) => Some(json!({"sentence": "a party"})),
            })
        }
    }

    /// The answer goes to the asker as a call. Where that call is refused, by the kernel or
    /// by the asker, the question is open again where it was; where it lands, it is closed.
    #[tokio::test]
    async fn an_answer_closes_its_question_only_when_the_asker_took_it() {
        let mut kernel = Kernel::new();
        kernel.bundles.register("party.tools", Party);
        let k = Arc::new(kernel);
        let root = holder(&k, "kernel_state");
        k.set_root(k.resolve_target(root.as_str()).unwrap());
        for (id, can) in [
            ("boss", json!({})),
            ("deaf", json!({})),
            (
                "desk",
                json!({"boss": {"call": ["send"]}, "deaf": {"call": ["send"]}}),
            ),
        ] {
            let made = crate::test_support::send_settled(
                &k,
                vec![Item::new(
                    "kernel",
                    json!({"type": "create_agent", "parent_id": "kernel",
                           "handler_module": "party.tools", "id": id, "can": can}),
                )],
            )
            .await
            .remove(0);
            assert_eq!(made.result["id"], id, "{}", made.result);
        }
        let desk = AgentId::from("desk");
        for (re, asker) in [(7, "nobody"), (8, "deaf"), (9, "boss")] {
            asked(&k, &desk, Some(asker), re).await;
        }
        let before = stored(&k, &desk);
        let say = |re: i64| {
            let call = json!({"type": "answer_inquiry", "re": re, "answer": "go"});
            crate::test_support::send_settled(&k, vec![Item::new("desk", call)])
        };
        for (re, asker) in [(7, "nobody"), (8, "deaf")] {
            let out = say(re).await.remove(0);
            assert_eq!(out.status, crate::Status::Errored, "{}", out.result);
            assert_eq!(out.result["reason"], refusal::TRANSPORT_ERROR);
            let error = out.result["error"].as_str().unwrap();
            let want = format!("desk: answer_inquiry: the answer did not reach {asker}: ");
            assert!(error.starts_with(&want), "{error}");
            assert_eq!(stored(&k, &desk), before, "open again, in its place");
        }
        let out = say(9).await.remove(0);
        assert_eq!(out.result, json!({"answered": 9, "asker": "boss"}));
        assert_eq!(open_count(&k, &desk), json!(2));
        let heard = k.extension::<Mutex<Vec<String>>>("party.heard");
        assert_eq!(
            *heard.lock().unwrap(),
            ["[reply to 9 · desk inquiry]\n{\"answer\":\"go\",\"request_id\":\"\"}"]
        );
    }
}
