//! Reply routing — where one pass's answer goes (#795).
//!
//! The model's own calls: each names a target, a payload and `reply_to`. Each goes
//! out through [`Kernel::call`] — the ack at once, the settle later — and each reply is
//! delivered, when it comes, as ONE message to its own `reply_to` (default: the agent
//! itself), tagged `[reply to <pid> · <target> <verb> · ↑<answer> · k of M in batch
//! <b>]`. Replies are never held until a batch is whole: each one wakes the agent, and
//! the ones that land while a pass runs are read by its next pass. An ack of a message
//! sent to another AI is stored and wakes nothing; a refusal wakes.
//!
//! Nothing here bounds how far the model goes, and nothing waits: every call is a `ps`
//! row and `cancel` kills it, so a runaway is visible and killable exactly like a script
//! agent's `while(true)`.
//!
//! The `_call_stack` recursion guard is NOT propagated from here: a call the model
//! makes to itself would trip [`fantastic_kernel::call_guard`] as a false cycle. The
//! INBOUND check lives in [`crate::verbs::send`].

pub mod header;

use crate::events::emit_status;
use crate::grammar::Grammar;
use crate::helpers::mint_batch_token;
use crate::history_view::point_to_docs;
use crate::state::state_for;
use crate::tool_parse::{calls_of, tools};
use fantastic_bundle::{py_repr_value, py_strip, quote_str};
use fantastic_kernel::outcome::Status;
use fantastic_kernel::{AgentId, Item, Kernel};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// What a call that named a VERB but no agent gets told.
///
/// A PROMPT, not a diagnostic — it is read by a model, so it names the SHAPE and
/// not just the fault, and it is byte-identical across runtimes (pinned by a
/// literal-text test). [`crate::tool_parse`] already translates a verb-named tool
/// into a send whenever the args say WHERE to send it; what reaches here named a
/// verb and no agent, and that is a gap only the model can close — guessing a
/// target would dispatch a write to whichever agent we picked.
///
/// A bare fault (e.g. for `{"name":"reflect","arguments":{"detail":"full"}}`)
/// tells the model nothing about how to retry, so it re-derives the envelope from
/// the system prompt instead. Every other error on this path states the fix; so
/// does this one.
pub fn no_target_error() -> &'static str {
    crate::REFUSALS.text("route.no_target")
}

/// What a send that names no verb gets told, `{target}` filled in.
///
/// NO VERB, NO SEND. Dispatched, it would be refused by the kernel about OUR shape
/// (`payload.type required`), naming neither what the model left out nor where it
/// stands in the call it wrote.
pub fn no_verb_error(target: &str) -> String {
    // `{target!r}`: the repr picks the quote (double when the text holds a
    // single one) and escapes `\`, `\t`, `\n` — wrapping the raw text in single
    // quotes printed `send to 'it's'` and `send to 'tab	there'`.
    crate::REFUSALS.render("route.no_verb", &[("target", &quote_str(target))])
}

/// HAND `text` TO `dest` as a message. `born` is `dest`'s incarnation (and, to the agent
/// itself, how often its work was stopped and cleared) when the routing decided it: a reply
/// that crosses its next boot answers a call the previous incarnation made, and one that
/// crosses a `stop` or a clear answers work it ended; each is kept as a `late` row that
/// wakes nothing.
///
/// To the agent itself the message is an arrival ([`crate::life::arrive`]); `wakes`
/// false stores it only (an ack, Q2). To another agent it is a `send` through
/// [`Kernel::call`]: an AI acks once the row is stored, and a refused hand-off is said
/// on `dest`'s inbox as a `failed` status, never dropped.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn deliver(
    kernel: &Arc<Kernel>,
    self_id: &AgentId,
    dest: &str,
    text: &str,
    client_id: &str,
    born: Born,
    notice: bool,
    wakes: bool,
) {
    deliver_with(
        kernel, self_id, dest, text, client_id, born, notice, wakes, None,
    )
    .await;
}

/// [`deliver`] with the images the row carries (a `recall` of an image row, #868): they
/// ride on a message to the agent itself only.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn deliver_with(
    kernel: &Arc<Kernel>,
    self_id: &AgentId,
    dest: &str,
    text: &str,
    client_id: &str,
    born: Born,
    notice: bool,
    wakes: bool,
    attached: Option<crate::images::Attached>,
) {
    let target_agent = AgentId::from(dest);
    let late = crate::state::incarnation(kernel, &target_agent) != born.0;
    if dest == self_id.as_str() {
        let own = OwnReply {
            text: text.to_string(),
            client_id: client_id.to_string(),
            born,
            notice,
            wakes,
            attached,
        };
        let me = self_id.clone();
        own.kept(kernel, self_id, move |r| async move {
            if let Err(e) = r {
                fantastic_kernel::elog!("  [ai] {me}: a reply could not be stored: {}", e.0);
            }
        })
        .await;
        return;
    }
    let mut payload = Map::new();
    payload.insert("type".to_string(), json!("send"));
    payload.insert("text".to_string(), json!(text));
    payload.insert("client_id".to_string(), json!(client_id));
    if late {
        // A LATE REPLY TO A PREVIOUS INCARNATION: the TARGET keeps it as a row (a store
        // keys every row by its writer), so it rides a `send` marked `late`.
        payload.insert("late".to_string(), json!(true));
    }
    // owed until the destination took it: its own arrival is counted from then
    crate::life::owe(kernel, self_id, 1);
    let (k, d, c, me) = (
        Arc::clone(kernel),
        dest.to_string(),
        client_id.to_string(),
        self_id.clone(),
    );
    let out = kernel
        .call(
            Item::new(AgentId::from(dest), Value::Object(payload)),
            move |out| async move {
                announce_failed(&k, &d, &c, &out).await;
                crate::life::owe(&k, &me, -1);
            },
        )
        .await;
    if out.status != Status::Accepted {
        announce_failed(kernel, dest, client_id, &out).await;
        crate::life::owe(kernel, self_id, -1);
    }
}

/// A reply (or this layer's own word) on its way into the agent's own memory.
#[derive(Clone)]
struct OwnReply {
    text: String,
    client_id: String,
    born: Born,
    notice: bool,
    wakes: bool,
    attached: Option<crate::images::Attached>,
}

impl OwnReply {
    /// KEPT WHILE THE STORE REFUSES IT: its call has acted (or its job has ended), and nobody
    /// else tells the model. Stored, and when the store refuses it, stored once more when the
    /// store takes rows again; the agent owes it until then. `next` gets its row, `None` for a
    /// `late` one.
    async fn kept<F, Fut>(self, kernel: &Arc<Kernel>, self_id: &AgentId, next: F)
    where
        F: FnOnce(crate::memory::MemResult<Option<i64>>) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        let (k, me, again) = (Arc::clone(kernel), self_id.clone(), self.clone());
        // owed until its row landed or was given up
        let owed = crate::life::Owed::new(kernel, self_id);
        self.store(kernel, self_id, move |r| async move {
            let e = match r {
                Ok(row) => {
                    owed.release();
                    return next(Ok(row)).await;
                }
                Err(e) => e,
            };
            fantastic_kernel::elog!("  [ai] {me}: a reply could not be stored yet: {}", e.0);
            fantastic_kernel::spawn_inherit(async move {
                let then = move |r| async move {
                    owed.release();
                    next(r).await;
                };
                if k.store_takes_rows().await {
                    again.store(&k, &me, then).await;
                } else {
                    then(Err(e)).await;
                }
            });
        })
        .await;
    }

    /// Its row written: an arrival, or a `late` row when the work it answers is over by now
    /// ([`deliver`]). `next` gets the arrival's row, `None` for a `late` one, or the store's
    /// refusal.
    async fn store<F, Fut>(self, kernel: &Arc<Kernel>, self_id: &AgentId, next: F)
    where
        F: FnOnce(crate::memory::MemResult<Option<i64>>) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = ()> + Send + 'static,
    {
        if self.born != Born::of(kernel, self_id.as_str()) {
            crate::verbs::save_late(self_id, kernel, &self.text, next, |next, r| async {
                next(r.map(|()| None)).await;
            })
            .await;
            return;
        }
        let m = crate::life::Incoming {
            text: self.text,
            client_id: self.client_id,
            origin: self_id.as_str().to_string(),
            notice: self.notice,
            attached: self.attached,
        };
        crate::life::arrive(kernel, self_id, m, self.wakes, next, |next, r| async {
            next(r.map(Some)).await;
        })
        .await;
    }
}

/// THE END OF A JOB of this agent, whose call started it in the chain `born` ([`job_ended`]):
/// kept as a reply to a call is, so a store that refuses it for a while loses it not (#1519).
/// `next` gets its row, `None` when that chain has ended and the end is a `late` row.
pub(crate) async fn take_job_end<F, Fut>(
    kernel: &Arc<Kernel>,
    self_id: &AgentId,
    text: &str,
    client_id: &str,
    born: Born,
    next: F,
) where
    F: FnOnce(crate::memory::MemResult<Option<i64>>) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let end = OwnReply {
        text: text.to_string(),
        client_id: client_id.to_string(),
        born,
        notice: false,
        wakes: true,
        attached: None,
    };
    end.kept(kernel, self_id, next).await;
}

/// A destination's incarnation, how often its work was stopped and how often it started a new
/// thread (a `context_clear`), read when the routing decided a delivery.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Born(u64, u64, u64);

impl Born {
    /// `dest`'s, now.
    pub(crate) fn of(kernel: &Kernel, dest: &str) -> Self {
        let id = AgentId::from(dest);
        let (stops, clears) = crate::life::ends(kernel, &id);
        Self(crate::state::incarnation(kernel, &id), stops, clears)
    }
}

/// ANNOUNCE A FAILED HANDOFF on the destination's inbox — the ordinary `status` event a
/// failed send produces (`detail.reason`/`detail.error`). `failed`/`timed_out` or any
/// truthy `error`; `cancelled` is not announced: an operator kill already told whoever
/// asked for it.
async fn announce_failed(
    kernel: &Arc<Kernel>,
    dest: &str,
    client_id: &str,
    out: &fantastic_kernel::Outcome,
) {
    let reply_error = out.result.get("error").filter(|v| !v.is_null());
    let failed = matches!(out.status, Status::Failed | Status::TimedOut) || reply_error.is_some();
    if !failed {
        return;
    }
    let why = reply_error.map_or_else(|| json!(out.status.as_str()), |e| e.clone());
    let target_id = AgentId::from(dest);
    let mut detail = Map::new();
    detail.insert("reason".to_string(), json!("error"));
    detail.insert("error".to_string(), why);
    emit_status(
        kernel,
        &state_for(kernel, &target_id),
        &target_id,
        client_id,
        "failed",
        detail,
    )
    .await;
}

/// Whether a stored reply text is the ACK of a message sent to an AI agent
/// (`[reply to N · <agent> send …]` carrying `accepted`): stored, never woken on (Q2).
#[must_use]
pub(crate) fn is_ack_text(text: &str) -> bool {
    let Some(tag) = header::reply(crate::grammar::Grammar::shipped(), text) else {
        return false;
    };
    let body = text.split_once('\n').map_or("", |(_, b)| b);
    tag.verb == "send" && body.contains("\"accepted\":true") && !body.contains("\"error\"")
}

/// The reply a model reads: the outcome's result with its raw reply body — any
/// verb may answer one — decoded utf-8 (replace) AT ITS SLOT, the
/// `render_reply` (`bytes are decoded utf-8 (replace)`) over a reply dict that
/// holds the bytes there. A `read_stream` chunk reads as its text in `bytes`.
fn reply_as_text(out: &fantastic_kernel::Outcome) -> std::borrow::Cow<'_, Value> {
    let Some(b) = &out.body else {
        return std::borrow::Cow::Borrowed(&out.result);
    };
    let mut shown = out.result.clone();
    let text = Value::String(String::from_utf8_lossy(&b.bytes).into_owned());
    // a slot the result cannot hold (a non-object reply) leaves it as it is
    let _ = b.place(&mut shown, text);
    std::borrow::Cow::Owned(shown)
}

/// The args echoed back with an error, minus `payload`, in the
/// `{k: v for k, v in args.items() if k != "payload"}`. Shows the model the
/// ROUTING it wrote, which is the part that was wrong, without re-quoting a
/// program body at it.
/// A title lives INSIDE the reply tag, so it may not carry the character that closes the
/// tag, the quote that closes the title, nor a newline that would end the tag line. Capped at 140
/// characters: it is a sentence, not a body.
fn clean_title(raw: Option<&str>) -> Option<String> {
    let text = raw?;
    let mut out = String::new();
    let mut gap = false;
    for c in text.chars() {
        if c == ']' || c == '"' || c == '\r' || c == '\n' {
            gap = true;
        } else {
            if gap && !out.is_empty() {
                out.push(' ');
            }
            gap = false;
            out.push(c);
        }
    }
    // THE STRIP (White_Space + `\x1c`–`\x1f`) and 140 CODE POINTS:
    // `trim()` left an information separator on the title.
    let out: String = py_strip(&out).chars().take(140).collect();
    (!out.is_empty()).then_some(out)
}

/// Expand every `<to>` list into one call per recipient, each carrying the whole
/// list in its payload. A call with no `<to>` passes through untouched.
pub(crate) fn fan_out(
    calls: Vec<crate::tool_parse::ToolCall>,
    message_id: Option<i64>,
) -> Vec<crate::tool_parse::ToolCall> {
    let mut out = Vec::with_capacity(calls.len());
    for call in calls {
        let recipients: Vec<String> = match call.arguments.get("to") {
            Some(Value::Array(items)) if !items.is_empty() => items
                .iter()
                .filter_map(Value::as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect(),
            _ => Vec::new(),
        };
        if call.name != "send" || recipients.is_empty() {
            // A PLAIN SEND TO A PEER AI carries `msg` too — the sending pass's
            // id — so the peer's `[from … · msg N]` header names something the
            // sender can be asked about (`payload.setdefault("msg")`).
            let mut call = call;
            let is_peer_send = call
                .arguments
                .get("payload")
                .and_then(|p| p.get("type"))
                .and_then(Value::as_str)
                == Some("send");
            if call.name == "send" && is_peer_send {
                let re = call.arguments.shift_remove("re");
                if let Some(Value::Object(p)) = call.arguments.get_mut("payload") {
                    if let Some(t) = message_id {
                        p.entry("msg".to_string()).or_insert(json!(t));
                    }
                    if let Some(r) = re {
                        p.insert("re".to_string(), r);
                    }
                }
            }
            out.push(call);
            continue;
        }
        let re = call.arguments.get("re").cloned();
        let base_payload = match call.arguments.get("payload") {
            Some(Value::Object(p)) => p.clone(),
            _ => Map::new(),
        };
        for r in &recipients {
            let mut payload = base_payload.clone();
            // The WHOLE list, in every copy — that is what makes it one message.
            payload.insert(
                "to".to_string(),
                Value::Array(recipients.iter().map(|x| json!(x)).collect()),
            );
            if let Some(t) = message_id {
                payload.insert("msg".to_string(), json!(t));
            }
            if let Some(v) = &re {
                payload.insert("re".to_string(), v.clone());
            }
            let mut args = Map::new();
            for (k, v) in &call.arguments {
                // `to` became the fan-out, `re` moved into the payload, and
                // `target_id` is the recipient this copy goes to.
                if k != "to" && k != "re" && k != "target_id" && k != "payload" {
                    args.insert(k.clone(), v.clone());
                }
            }
            args.insert("target_id".to_string(), json!(r));
            args.insert("payload".to_string(), Value::Object(payload));
            out.push(crate::tool_parse::ToolCall {
                id: call.id.clone(),
                name: "send".to_string(),
                arguments: args,
            });
        }
    }
    out
}

/// How to get a reply's body again, in ONE line: the replying agent's own
/// `origin` when it wrote one (a file_bridge read names path, range and version);
/// otherwise the call that produced it — re-sending it may not give the same
/// bytes, and the line says so.
#[must_use]
pub fn origin_line(result: &Value, target: &str, payload: &Value) -> String {
    if let Some(o) = result.get("origin").and_then(Value::as_str) {
        if !py_strip(o).is_empty() {
            return fantastic_bundle::py_split_whitespace(o)
                .join(" ")
                .chars()
                .take(300)
                .collect();
        }
    }
    crate::model_format::stored::resend(target, payload)
}

fn you_sent(args: &Map<String, Value>) -> Value {
    let mut out = Map::new();
    for (k, v) in args {
        if k != "payload" {
            out.insert(k.clone(), v.clone());
        }
    }
    Value::Object(out)
}

/// An `inquiry` an AI received and has not answered yet — the value of
/// [`open_inquiries`]: the asker (`None` for the operator), the pid its reply
/// tag carries, the asker's own thread, and the request id.
#[derive(Clone)]
pub(crate) struct OpenInquiry {
    pub(crate) asker: Option<String>,
    pub(crate) pid: String,
    pub(crate) reply_client: String,
    pub(crate) request_id: Value,
    /// The receiver's pass in flight when it came, or its last one.
    pub(crate) came: u64,
}

/// OPEN INQUIRIES (fully async), by the receiver's chain
/// `(receiver, client_id)`. The answer the model gives in ANY pass of that chain —
/// or the news that it ended without one — goes to the asker as a later message
/// under the inquiry's pid. Kept on the kernel ([`Kernel::extension`]), so two kernels in
/// one process never see each other's inquiries.
pub(crate) fn open_inquiries(
    kernel: &Kernel,
) -> Arc<Mutex<HashMap<(String, String), OpenInquiry>>> {
    kernel.extension::<Mutex<HashMap<(String, String), OpenInquiry>>>("ai_core.open_inquiries")
}

/// The askers of the inquiries `receiver` has received and not yet answered: sorted,
/// each once. The operator (no calling agent) is named `"operator"`, the name
/// `stop` already gives it (`verbs.rs`).
pub(crate) fn inquiry_askers(kernel: &Kernel, receiver: &str) -> Vec<String> {
    let mut askers: Vec<String> = open_inquiries(kernel)
        .lock()
        .expect("open inquiries poisoned")
        .iter()
        .filter(|((r, _), _)| r == receiver)
        .map(|(_, o)| o.asker.clone().unwrap_or_else(|| "operator".to_string()))
        .collect();
    askers.sort();
    askers.dedup();
    askers
}

/// Close the inquiry this chain `(self_id, client_id)` is answering: hand `body`
/// (`{answer}` or `{error}`) to its asker as `[reply to <pid> · <self_id> inquiry]`.
/// The answer is THIS agent's own send to the asker, gated like
/// any; a refused delivery is told to this agent. An operator's inquiry has no
/// conversation to land in: the answer is an event on this agent's inbox. No-op
/// when nothing is open.
pub(crate) async fn close_inquiry(
    kernel: &Arc<Kernel>,
    self_id: &str,
    client_id: &str,
    body: Map<String, Value>,
) {
    let open = open_inquiries(kernel)
        .lock()
        .expect("open inquiries poisoned")
        .remove(&(self_id.to_string(), client_id.to_string()));
    let Some(open) = open else {
        return;
    };
    let me = AgentId::from(self_id);
    if let Some((asker, payload)) = answer_to(kernel, &me, open, body).await {
        deliver_answer(kernel, &me, client_id, &asker, payload).await;
    }
}

/// What the asker of `open` is sent: itself and its message, `body` under the inquiry's pid. An
/// operator has no conversation to land in: it is an event on this agent's inbox, said here.
async fn answer_to(
    kernel: &Arc<Kernel>,
    self_id: &AgentId,
    open: OpenInquiry,
    mut body: Map<String, Value>,
) -> Option<(AgentId, Value)> {
    body.insert("request_id".to_string(), open.request_id);
    let Some(asker) = open.asker else {
        let mut ev = Map::new();
        ev.insert("type".to_string(), json!("inquiry_answer"));
        ev.insert("re".to_string(), json!(open.pid));
        ev.extend(body);
        kernel.emit(self_id, Value::Object(ev)).await;
        return None;
    };
    let shown: Map<String, Value> = body.into_iter().filter(|(_, v)| !v.is_null()).collect();
    let text = format!(
        "{}\n{}",
        header::reply_head(
            Grammar::shipped(),
            &open.pid,
            (self_id.as_str(), "inquiry"),
            None,
            None,
            None
        ),
        crate::tool_parse::render_reply(&Value::Object(shown))
    );
    let payload = json!({"type": "send", "text": text, "client_id": open.reply_client});
    Some((AgentId::from(asker.as_str()), payload))
}

/// The answer, sent AS THIS AGENT into the asker's conversation through
/// [`Kernel::call`]: an AI asker acks once the row is stored, and nothing waits. A
/// REFUSED answer is not dropped: this agent is told why, as a notice.
async fn deliver_answer(
    kernel: &Arc<Kernel>,
    self_id: &AgentId,
    client_id: &str,
    asker: &AgentId,
    payload: Value,
) {
    let (k, me, cid, who) = (
        Arc::clone(kernel),
        self_id.clone(),
        client_id.to_string(),
        asker.clone(),
    );
    crate::life::owe(kernel, self_id, 1);
    let out = kernel
        .call(Item::new(asker.clone(), payload), move |out| async move {
            answer_refused(&k, &me, &cid, who.as_str(), &out).await;
            crate::life::owe(&k, &me, -1);
        })
        .await;
    if out.status != Status::Accepted {
        answer_refused(kernel, self_id, client_id, asker.as_str(), &out).await;
        crate::life::owe(kernel, self_id, -1);
    }
}

/// An inquiry answer the asker did not take: this agent is told, as a notice.
async fn answer_refused(
    kernel: &Arc<Kernel>,
    self_id: &AgentId,
    client_id: &str,
    asker: &str,
    out: &fantastic_kernel::Outcome,
) {
    let err = fantastic_kernel::refusal::error_text(&out.result);
    if err.is_some() || matches!(out.status, Status::Failed | Status::TimedOut) {
        let why = err.unwrap_or_else(|| out.status.as_str().to_string());
        crate::life::notice(
            kernel,
            self_id,
            &crate::REFUSALS.render(
                "route.answer_lost",
                &[("asker", &asker.to_string()), ("why", &why)],
            ),
            client_id,
        )
        .await;
    }
}

/// The chains of the questions open to this agent that its model has read, asked WHILE ITS PASS
/// RUNS: once that ends the next one may read a newer question before this answer's calls go out,
/// and the answer is not for that one.
pub(crate) fn questions_read(kernel: &Arc<Kernel>, self_id: &AgentId) -> Vec<String> {
    let mine: Vec<(String, u64)> = {
        let table = open_inquiries(kernel);
        let open = table.lock().expect("open inquiries poisoned");
        open.iter()
            .filter(|(chain, _)| chain.0 == self_id.as_str())
            .map(|(chain, q)| (chain.1.clone(), q.came))
            .collect()
    };
    mine.into_iter()
        .filter(|(chain, came)| crate::life::read_before(kernel, self_id, chain, *came))
        .map(|(chain, _)| chain)
        .collect()
}

/// The model's `inquiry_answer`: delivered to the asker of the inquiry this pass's
/// messages belong to (`clients`, the first that has one open), else of the only one this agent
/// has open of those its pass had read (`read`). `Some` is the error block for the model — nothing
/// to answer, or the placeholder.
pub(crate) async fn answer_inquiry(
    kernel: &Arc<Kernel>,
    self_id: &str,
    (clients, read): (&[String], &[String]),
    call: &crate::tool_parse::ToolCall,
) -> Option<String> {
    let open = {
        let table = open_inquiries(kernel);
        let open = table.lock().expect("open inquiries poisoned");
        let is_open = |c: &&String| open.contains_key(&(self_id.to_string(), (*c).clone()));
        clients
            .iter()
            .find(is_open)
            .or_else(|| {
                // another message woke this pass (#1519): the one question open is the one meant
                let mut mine = read.iter().filter(is_open);
                mine.next().filter(|_| mine.next().is_none())
            })
            .cloned()
    };
    let Some(client_id) = open else {
        return Some(crate::REFUSALS.text("route.nothing_asked").to_string());
    };
    let tools::InquiryAnswer { answer } = match tools::read(&call.arguments) {
        Ok(given) => given,
        Err(refused) => return Some(crate::tool_parse::render_reply(&refused)),
    };
    // THE PLACEHOLDER IS NOT AN ANSWER — a model copies the shown example back
    // verbatim (e.g. "..." written as the verdict).
    if py_strip(&answer).trim_matches('.').is_empty() {
        return Some(crate::REFUSALS.render(
            "route.placeholder",
            &[("answer", &py_repr_value(&json!(answer)))],
        ));
    }
    let mut body = Map::new();
    body.insert("answer".to_string(), json!(answer));
    close_inquiry(kernel, self_id, &client_id, body).await;
    None
}

/// The model's `keep`: `<of>` the id a reply block names, `<summary>` what to keep of
/// it. `Some` is the error block for the model.
async fn keep_note(
    kernel: &Arc<Kernel>,
    self_id: &AgentId,
    client_id: &str,
    call: &crate::tool_parse::ToolCall,
) -> Option<String> {
    let tools::Keep { of, summary } = match tools::read(&call.arguments) {
        Ok(keep) => keep,
        Err(refused) => return Some(crate::tool_parse::render_reply(&refused)),
    };
    if let Err(why) = crate::memory::keep_check(self_id, kernel, of) {
        return Some(why);
    }
    // THE `keep` ROW (the stores only append), written by a step (#795); a store that
    // refuses it is told to the agent as a notice
    let row = json!({"kind": "keep", "of": of, "summary": summary});
    let (k, me, cid) = (Arc::clone(kernel), self_id.clone(), client_id.to_string());
    crate::life::owe(kernel, self_id, 1);
    crate::steps::append(self_id, kernel, &[row], (), move |(), r| async move {
        if let Err(e) = r {
            let text = format!(
                "{}\nkeep: {}",
                header::reply_head(Grammar::shipped(), "-", ("-", "-"), None, None, None),
                e.0
            );
            deliver(
                &k,
                &me,
                me.as_str(),
                &text,
                &cid,
                Born::of(&k, me.as_str()),
                true,
                true,
            )
            .await;
        }
        crate::life::owe(&k, &me, -1);
    })
    .await;
    None
}

/// THE JOBS THIS AGENT'S CALLS STARTED (#961), by `(agent, job_id)`: the chain of the
/// call that started each: its incarnation, stops and clears when the routing decided). Kept on the kernel past a delete, as the
/// incarnation is: a job of a deleted agent's chain is still that chain's.
type JobChains = Mutex<HashMap<(String, i64), Born>>;

fn jobs(kernel: &Kernel) -> Arc<JobChains> {
    kernel.extension::<JobChains>("ai_core.job_chains")
}

/// The job id an exec job's end message names: its text opens with
/// `[exec job <id> ended]` (`fantastic-exec/src/res/exit_message.txt`). A view reads it too:
/// a chat's own job ended (#1290).
#[must_use]
pub fn ended_job_id(text: &str) -> Option<i64> {
    text.strip_prefix(crate::REFUSALS.text("route.exec_job_open"))?
        .split_once(" ended]")?
        .0
        .parse()
        .ok()
}

/// THE END OF A JOB THIS AGENT STARTED, from its own end message (sent as the agent's own
/// call): the chain whose call started it. Once that chain has ended (a stop, a clear, a
/// previous incarnation) the message is kept as a `late` row and wakes nothing, as a
/// late reply is ([`crate::verbs::save_late`]). An answer with no call did not end
/// its chain. The job is forgotten here: its end comes once. A job no call of this agent
/// started, or whose start is not answered yet, is of the chain of now. `None`: the text is no
/// job end.
pub(crate) fn job_ended(kernel: &Kernel, self_id: &AgentId, text: &str) -> Option<Born> {
    let job = ended_job_id(text)?;
    let born = jobs(kernel)
        .lock()
        .expect("jobs poisoned")
        .remove(&(self_id.as_str().to_string(), job));
    Some(born.unwrap_or_else(|| Born::of(kernel, self_id.as_str())))
}

/// A DELETED AGENT'S OPEN INQUIRIES ([`crate::verbs::on_delete`]): no answer can come from it
/// now, and each asker is told so, as a send to it would say (#1519). Sent as the agent, which
/// keeps nothing of it: no state is made for it again.
pub(crate) async fn forget(kernel: &Arc<Kernel>, self_id: &AgentId) {
    let mut left = Vec::new();
    open_inquiries(kernel)
        .lock()
        .expect("open inquiries poisoned")
        .retain(|chain, open| {
            let mine = chain.0 == self_id.as_str();
            if mine {
                left.push(open.clone());
            }
            !mine
        });
    for open in left {
        let mut body = Map::new();
        let gone = kernel.unknown_to(None, self_id.as_str());
        body.insert("error".to_string(), gone["error"].clone());
        let Some((asker, payload)) = answer_to(kernel, self_id, open, body).await else {
            continue;
        };
        let me = self_id.clone();
        let said = move |out: fantastic_kernel::Outcome| async move {
            if out.status != Status::Completed {
                fantastic_kernel::elog!(
                    "  [ai] {me}: an asker was not told it is deleted: {}",
                    out.result
                );
            }
        };
        kernel.call(Item::new(asker, payload), said).await;
    }
}

/// What one pass's routing takes: its answer and where it came from.
pub(crate) struct Routed {
    /// The agent's own incarnation, stops and clears when its pass ended.
    pub(crate) own: Born,
    /// Its calls whose replies come back, counted while they are out ([`crate::life::Asked`]).
    pub(crate) asked: Option<Arc<crate::life::Asked>>,
    /// The answer's raw text (thinking marked).
    pub(crate) text: String,
    /// The client id of the pass.
    pub(crate) client_id: String,
    /// The client ids of every message the pass read: an inquiry answer goes to the
    /// first that has one open.
    pub(crate) clients: Vec<String>,
    /// The chains of the questions its model has read and not answered ([`questions_read`]).
    pub(crate) read: Vec<String>,
    /// The AI layer's per-call deadline — the KERNEL defaults nothing; the model may
    /// override it per call with a `timeout` arg in the envelope.
    pub(crate) send_timeout: f64,
    /// The backend's window ([`crate::agent_loop::BackendConfig::model_window`]): the
    /// inline cap a reply body is measured against.
    pub(crate) model_window: i64,
    /// The dialect of the pass: what the chat reads its replies in.
    pub(crate) dialect: &'static crate::dialect::Dialect,
    /// The answer's row: every reply's `↑` and batch token.
    pub(crate) message_id: Option<i64>,
    /// The model stopped with a block open: the pass sends nothing, its closed calls
    /// included.
    pub(crate) cut: bool,
    /// The report of the answer's bad blocks, its other calls going out: told to the
    /// agent as its own text, beside their replies.
    pub(crate) slips: Option<String>,
    /// The note that this answer is the same as the ones before it (#1363): stored before its
    /// calls go out and waking nothing, so it is read with their reply.
    pub(crate) again: Option<String>,
}

/// The schemas a pass's calls to agents on CONNECTED kernels are read by, asked of each
/// peer before the calls go out (#719): `(target, verb)` → the peer's schema (`None`: it
/// declares none).
type PeerSchemas = HashMap<(String, String), Option<Value>>;

/// Honour where this pass's answer goes. THE MODEL'S CALLS ARE THE AGENT'S CALLS: this
/// runs in a task the agent's pass spawned (`Kernel::spawn_task`), so every call is the
/// agent's and is gated as the agent. It ends once every call is OUT: each reply comes
/// later, as a message. A call to an agent on a connected kernel is read by that
/// kernel's schema first: each is asked as a step (#795), and the calls go out once
/// every peer answered.
pub(crate) async fn route_reply(self_id: AgentId, kernel: Arc<Kernel>, routed: Routed) {
    let wanted = peer_schemas_wanted(&kernel, &routed);
    if wanted.is_empty() {
        return route_typed(self_id, kernel, routed, PeerSchemas::new()).await;
    }
    ask_schemas(kernel, wanted.into(), PeerSchemas::new(), self_id, routed).await;
}

/// The `(target, verb)` of every call of the answer to an agent on a connected kernel
/// that this kernel does not declare.
fn peer_schemas_wanted(kernel: &Arc<Kernel>, routed: &Routed) -> Vec<(String, String)> {
    if routed.cut {
        return Vec::new();
    }
    let calls = calls_of(crate::grammar::Grammar::shipped(), &routed.text);
    let mut out: Vec<(String, String)> = Vec::new();
    for call in fan_out(calls, routed.message_id) {
        if control(&call.name) {
            continue;
        }
        let args = &call.arguments;
        let Some(target) = args
            .get("target_id")
            .or_else(|| args.get("target"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let Some(verb) = args
            .get("payload")
            .and_then(|p| p.get("type"))
            .and_then(Value::as_str)
        else {
            continue;
        };
        let key = (target.to_string(), verb.to_string());
        if fantastic_kernel::typing::needs_remote_schema(kernel, target, verb)
            && !out.contains(&key)
        {
            out.push(key);
        }
    }
    out
}

/// Ask each peer for the schema of the next wanted `(target, verb)` (a step); once all
/// answered, route with them.
fn ask_schemas(
    kernel: Arc<Kernel>,
    mut left: std::collections::VecDeque<(String, String)>,
    mut got: PeerSchemas,
    self_id: AgentId,
    routed: Routed,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
    Box::pin(async move {
        let Some((target, verb)) = left.pop_front() else {
            return route_typed(self_id, kernel, routed, got).await;
        };
        let k = Arc::clone(&kernel);
        let key = (target.clone(), verb.clone());
        fantastic_kernel::typing::remote_schema(
            &kernel,
            &target,
            &verb,
            move |schema| async move {
                got.insert(key, schema);
                ask_schemas(k, left, got, self_id, routed).await;
            },
        )
        .await;
    })
}

/// [`route_reply`] with the peers' schemas read.
async fn route_typed(
    self_id: AgentId,
    kernel: Arc<Kernel>,
    routed: Routed,
    peer_schemas: PeerSchemas,
) {
    let Routed {
        own,
        asked,
        text,
        client_id,
        clients,
        read,
        send_timeout,
        model_window,
        dialect,
        message_id,
        cut,
        slips,
        again,
    } = routed;
    // ONLY THE ANSWER ACTS: calls written inside thinking are
    // read as thinking — dispatch reads the answer ([`calls_of`]).
    // A malformed or foreign call never reaches this point: the pass re-asked its model
    // inside the attempt loop (#766), so the answer routed is the accepted one. Its calls
    // are read in the set the chat offers (#709): a call the reader refused as no tool of
    // it (a `line_summary` the record leaves off) stands in a stored answer of our form
    // beside the calls that ran, and is told once, by the reader (#1252).
    let offering = crate::grammar::Grammar::offering(crate::line_summary::offered(
        &crate::helpers::agent_meta(&self_id, &kernel),
    ));
    let calls: Vec<crate::tool_parse::ToolCall> = if cut {
        Vec::new()
    } else {
        calls_of(offering, &text)
    };
    // Everything owed to a destination, in the order the model wrote it: each reply is
    // its own message, tagged with its place in the batch (`k of M`).
    let mut units: Vec<Unit> = Vec::new();

    // `stop` (#766, 1.8): the model says the work cannot be done, and why. The reason of
    // its first `stop` that has one; the reader refused a `stop` without one (S25).
    let stop_called: Option<String> = calls.iter().filter(|c| c.name == "stop").find_map(|c| {
        c.arguments
            .get("reason")
            .and_then(Value::as_str)
            .filter(|r| !r.trim().is_empty())
            .map(str::to_string)
    });
    // EVERY CALL GOES OUT AT ONCE, each through `Kernel::call` (concurrent,
    // side-effect order across calls undefined), and each reply is ONE message when
    // it comes (#795, Q3): never held until the batch is whole, because that would be
    // a wait. The tag's `k of M` is the call's place, `N still running` what is to come.
    let mut items: Vec<Item> = Vec::new();
    // The deadline each item runs under, as the model is told it (parallel to
    // `items`): the call's own `timeout` as given, else the route default.
    let mut deadlines: Vec<String> = Vec::new();
    // What each item was sent — its target as the model wrote it and its payload —
    // for the origin line of a digested reply and the grants-cache refresh.
    let mut payloads: Vec<(String, Value)> = Vec::new();

    // ONE COPY PER RECIPIENT. A `<to>` list is not a group address the kernel
    // knows about — there is no such thing; every send reaches exactly one
    // agent. What the list buys is that each copy carries the WHOLE list, so a
    // recipient can see who else heard it and reply to the same group instead of
    // forking a private conversation the others never see.
    let calls = fan_out(calls, message_id);
    // THE ANSWER to an inquiry this chain received goes to the asker now, under the
    // inquiry's pid; an answer with nothing to answer, or a placeholder, is told so.
    for call in calls.iter().filter(|c| c.name == "inquiry_answer") {
        let to = (&clients[..], &read[..]);
        if let Some(err) = answer_inquiry(&kernel, self_id.as_str(), to, call).await {
            units.push(Unit {
                dest: self_id.as_str().to_string(),
                target: "-".to_string(),
                verb: "-".to_string(),
                idx: None,
                body: Some(err),
                title: None,
            });
        }
    }

    // THE BAD BLOCKS of an answer whose other calls go out: told once, as this layer's text
    if let Some(report) = slips.filter(|_| !cut) {
        units.push(Unit {
            dest: self_id.as_str().to_string(),
            target: "-".to_string(),
            verb: "-".to_string(),
            idx: None,
            body: Some(report),
            title: None,
        });
    }

    // WHAT THE MODEL KEEPS of a reply that will fold (#641): stored for the fold; a
    // reply that is not in the conversation is refused, saying so.
    for call in calls.iter().filter(|c| c.name == "keep") {
        if let Some(err) = keep_note(&kernel, &self_id, &client_id, call).await {
            units.push(Unit {
                dest: self_id.as_str().to_string(),
                target: "-".to_string(),
                verb: "-".to_string(),
                idx: None,
                body: Some(err),
                title: None,
            });
        }
    }

    // WHAT THE CHAT DOES NOW (#709): its current line, kept and published; a call without
    // a line is told so (a chat that does not offer it never reads the call).
    for call in calls.iter().filter(|c| c.name == crate::line_summary::CALL) {
        if let Some(err) = crate::line_summary::take(&kernel, &self_id, call).await {
            units.push(Unit {
                dest: self_id.as_str().to_string(),
                target: "-".to_string(),
                verb: "-".to_string(),
                idx: None,
                body: Some(err),
                title: None,
            });
        }
    }

    for call in calls {
        if control(&call.name) {
            // CONTROL CALLS, not dispatches. `inquiry_answer` hands this
            // pass's answer back to whoever sent the inquiry (the `inquiry` verb
            // reads it); `stop` ends the chain as failed. None is a send, none is an
            // error.
            continue;
        }
        let args = &call.arguments;
        let chosen: Option<&Value> = args.get("target_id").or_else(|| args.get("target"));
        let target: Option<&str> = chosen
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        // `reply_to` DEFAULTS TO SELF. An omitted key means the model gets its
        // own answer back, not that the answer is thrown away.
        //
        // A fire-and-forget default makes the one failure a model can never
        // debug: a key left out of an otherwise perfect call runs, its result
        // is dropped, and the chain dies with no reply, no error, and nothing
        // to see. From inside the model that is indistinguishable from being
        // finished.
        //
        // Stopping is still the default and still costs nothing — it is
        // emitting NO call. A dropped key costs a wasted pass instead of
        // the whole task, and discarding a reply is something you must SAY
        // (`reply_to: null` / "none"), which is the right way round.
        // The tag grammar reads text (`<reply_to>1001</reply_to>` is "1001"): a
        // number is an id the model wrote, never "discard" — it is checked like
        // any id below.
        let reply_to: Option<String> = match args.get("reply_to") {
            Some(v) => match v {
                Value::String(s) => Some(s.clone()),
                _ => None,
            }
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .filter(|s| !matches!(s.to_lowercase().as_str(), "none" | "null" | "nobody"))
            .map(str::to_string),
            None => Some(self_id.as_str().to_string()),
        };
        let reply_to = reply_to.map(|r| {
            if r == "self" {
                self_id.as_str().to_string()
            } else {
                r
            }
        });

        let Some(target) = target else {
            if let Some(rt) = reply_to {
                let body = json!({"error": no_target_error(), "you_sent": you_sent(args)});
                units.push(Unit {
                    dest: rt,
                    target: "-".to_string(),
                    verb: "-".to_string(),
                    idx: None,
                    body: Some(crate::tool_parse::render_reply(&body)),
                    title: None,
                });
            }
            continue;
        };
        // A REPLY ADDRESSED TO NOBODY IS LOST. `reply_to` is where this call's
        // answer goes, never an argument the target sees; one naming no agent would
        // fail the delivery on that missing agent's inbox, so nobody sees it and the
        // model never learns what its call did. Nothing is dispatched; the model is
        // told. An agent this one may not `send` to is nobody to it: the same answer. A peer
        // address (`<guid>|<agent>`) is the peer's to resolve.
        if let Some(rt) = reply_to.as_deref() {
            let reached = || {
                kernel
                    .resolve_target(rt)
                    .is_some_and(|a| kernel.may_call(&self_id, "send", &a.id))
            };
            if rt != self_id.as_str() && !rt.contains('|') && !reached() {
                let verb = match args.get("payload") {
                    Some(Value::Object(p)) => {
                        p.get("type").map_or("?".to_string(), crate::helpers::shown)
                    }
                    _ => "-".to_string(),
                };
                let body = json!({
                    "error": crate::REFUSALS.render(
                        "route.reply_to_unknown",
                        &[("reply_to", &quote_str(rt)), ("target", &quote_str(target))],
                    ),
                    "target": target,
                    "reply_to": rt,
                });
                units.push(Unit {
                    dest: self_id.as_str().to_string(),
                    target: target.to_string(),
                    verb,
                    idx: None,
                    body: Some(crate::tool_parse::render_reply(&body)),
                    title: None,
                });
                continue;
            }
        }
        // what stands beside the routing is the payload, and its `type` the verb. A call with
        // none is no call to anyone: the chat that wrote it is told, wherever its answer was
        // to go. (A `type` that is no text is the target's to refuse.)
        let named = |p: &&Value| !p["type"].is_null() && p["type"] != "";
        let Some(Value::Object(payload)) = args.get("payload").filter(named) else {
            let body = json!({
                "error": no_verb_error(target),
                "target": target,
                "you_sent": you_sent(args),
            });
            units.push(Unit {
                dest: self_id.as_str().to_string(),
                target: target.to_string(),
                verb: "-".to_string(),
                idx: None,
                body: Some(crate::tool_parse::render_reply(&body)),
                title: None,
            });
            continue;
        };

        let mut payload = payload.clone();
        // what the target's verb declares, its own or its connected kernel's: does it take
        // a client
        let remote = payload
            .get("type")
            .and_then(Value::as_str)
            .and_then(|verb| peer_schemas.get(&(target.to_string(), verb.to_string())))
            .and_then(Option::as_ref);
        let schema = payload
            .get("type")
            .and_then(Value::as_str)
            .and_then(|verb| {
                fantastic_kernel::typing::verb_schema(&kernel, target, verb, &Map::new())
            })
            .or_else(|| remote.cloned());
        let declares = |field: &str| {
            schema
                .as_ref()
                .is_some_and(|s| s["properties"].get(field).is_some())
        };
        let requires = |field: &str| {
            schema.as_ref().is_some_and(|s| {
                s["required"]
                    .as_array()
                    .is_some_and(|r| r.iter().any(|f| f.as_str() == Some(field)))
            })
        };
        // A CALL THE MODEL MAKES BELONGS TO THE CLIENT WHOSE PASS IT IS (#920: no call
        // takes a default client). A self-call inherits its conversation: `grep`, `pull`
        // and `recall` are per-client, and without it a model-issued `grep` lands on another
        // client and returns `total=0` against a store full of matches. A call to another
        // agent whose verb requires a client (`send`) names the pass's client too.
        if !payload.contains_key("client_id")
            && declares("client_id")
            && (target == self_id.as_str() || requires("client_id"))
        {
            payload.insert("client_id".to_string(), json!(client_id));
        }
        // The call's own bounds, read by its declaration ([`tools::Send`]). The payload is
        // read by the agent it goes to.
        let bounds: tools::Send = match tools::read(args) {
            Ok(bounds) => bounds,
            Err(refused) => {
                // a `reply_to` that is no id names nobody to tell
                let told = (refused["arg"] == "reply_to")
                    .then(|| self_id.as_str().to_string())
                    .or(reply_to);
                if let Some(rt) = told {
                    units.push(Unit {
                        dest: rt,
                        target: target.to_string(),
                        verb: "-".to_string(),
                        idx: None,
                        body: Some(crate::tool_parse::render_reply(&refused)),
                        title: None,
                    });
                }
                continue;
            }
        };
        // `payload.get("type", "?")`, then `str()` into the reply tag: a
        // NON-STRING type tags the reply with its own text (`… a 42 …`,
        // `… a True …`, `… a {'a': 'x'} …`), and `?` means the key was ABSENT.
        // `as_str().unwrap_or("?")` printed `?` for every one of them.
        let verb = match payload.get("type") {
            Some(v) => crate::helpers::shown(v),
            None => "?".to_string(),
        };
        // THE `bytes` ARGUMENT IS RAW BYTES, NOT A JSON STRING.
        // The parser returns `raw.encode("utf-8")` for the one argument
        // named `bytes`, so the value that reaches a handler is TYPED — which
        // is why `file_bridge.write_stream` can refuse `bytes: "abc"` from a
        // wire client (`isinstance(data, bytes)`) while a model's `<bytes>`
        // document still writes. `serde_json::Value` has no bytes variant, so
        // the item's BINARY CHANNEL is that type: the key leaves the JSON
        // header and the document rides beside it, raw. Carrying it as a JSON
        // string instead made the two indistinguishable, and rust wrote `abc`
        // where it refused.
        let document = match payload.get("bytes") {
            Some(Value::String(s)) => Some(s.clone().into_bytes()),
            _ => None,
        };
        if document.is_some() {
            payload.shift_remove("bytes");
        }
        // THE ASKER'S THREAD rides an inquiry, so the answer that comes back later
        // (fully async) lands where this chain is working.
        if declares("reply_client_id") {
            payload.insert("reply_client_id".to_string(), json!(client_id));
        }
        payloads.push((target.to_string(), Value::Object(payload.clone())));
        let mut item = Item::new(AgentId::from(target), Value::Object(payload.clone()));
        if let Some(doc) = document {
            item = item.with_binary_key("bytes", doc);
        }
        // EVERY dispatched call carries the layer's deadline. The KERNEL defaults
        // nothing, so without it a call to a handler that never returns would never
        // reply — no timeout block, the work simply stops. Set BEFORE the model's own `timeout` arg, which
        // overrides it; the kernel validates that value, so a bad one settles
        // as a refusal the model can read.
        item = item.with_timeout(send_timeout);
        // The model may NAME the execution (dedup/join across retries) and may
        // bound its own call; each is carried in its declared type. A verb's own `id`
        // (`delete_agent`, ...) is in `payload` and reaches the target.
        if let Some(id) = bounds.id {
            item = item.with_id(id);
        }
        if let Some(t) = bounds.timeout {
            item = item.with_timeout(t);
        }
        if let Some(r) = bounds.retries {
            item = item.with_retries(r);
        }
        item = item.with_reply_to(match &reply_to {
            Some(rt) => fantastic_kernel::ReplyTo::Agent(AgentId::from(rt.as_str())),
            None => fantastic_kernel::ReplyTo::Row,
        });
        items.push(item);
        deadlines.push(
            args.get("timeout")
                .filter(|t| !t.is_null())
                .map(crate::helpers::shown)
                .unwrap_or_else(|| fantastic_bundle::py_float_repr(send_timeout)),
        );
        // Fire-and-forget: it acted, nobody awaits the answer. Deliberately
        // NOT counted in M — the model is owed a count of what it will
        // actually receive.
        if let Some(rt) = reply_to {
            units.push(Unit {
                dest: rt,
                target: target.to_string(),
                verb,
                idx: Some(items.len() - 1),
                body: None,
                title: clean_title(bounds.title.as_deref()),
            });
        }
    }

    // THE TAIL: an answer reaching here has calls, or none (it ends the work, #1359), or
    // it was cut and dispatched nothing. The next message wakes the agent.
    let meta = crate::helpers::agent_meta(&self_id, &kernel);
    let batch = Batch {
        self_id: self_id.clone(),
        client_id: client_id.clone(),
        message_id,
        // A FRESH token per pass, shared across destinations; the answer's own id when
        // it has one, so every `↑` and every `batch` names a row the model can see.
        token: message_id.map_or_else(mint_batch_token, |t| t.to_string()),
        cap: crate::context::inline_cap(&meta, model_window),
        dialect,
        // this agent's own chain: a job a call of it starts is this chain's, even when a
        // clear lands before the `start` replies
        own,
        left: tokio::sync::Mutex::new(units.iter().filter(|u| u.idx.is_some()).fold(
            HashMap::new(),
            |mut m, u| {
                *m.entry(u.dest.clone()).or_insert(0) += 1;
                m
            },
        )),
    };
    let owed: HashMap<String, usize> = units.iter().fold(HashMap::new(), |mut m, u| {
        *m.entry(u.dest.clone()).or_insert(0) += 1;
        m
    });
    // EVERY DESTINATION'S INCARNATION, READ NOW, when the routing decides: a target that
    // reboots meanwhile is still judged against the incarnation this pass addressed.
    let born: HashMap<String, Born> = owed
        .keys()
        .map(|d| {
            let to_self = d == self_id.as_str();
            let b = if to_self { own } else { Born::of(&kernel, d) };
            (d.clone(), b)
        })
        .collect();
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut said: Vec<(String, Vec<String>)> = Vec::new();
    let mut by_item: HashMap<usize, Owed> = HashMap::new();
    for u in units {
        let k = {
            let n = seen.entry(u.dest.clone()).or_insert(0);
            *n += 1;
            *n
        };
        let m = owed.get(&u.dest).copied().unwrap_or(1);
        match u.idx {
            // THIS LAYER'S OWN TEXT (a refusal before dispatch): one message per
            // destination, now
            None => {
                let left = batch.left.lock().await.get(&u.dest).copied().unwrap_or(0);
                let block = batch.block(
                    "-",
                    &u.target,
                    &u.verb,
                    u.title.as_deref(),
                    (k, m, left),
                    &u.body.unwrap_or_default(),
                );
                match said.iter_mut().find(|(d, _)| *d == u.dest) {
                    Some((_, b)) => b.push(block),
                    None => said.push((u.dest, vec![block])),
                }
            }
            Some(i) => {
                by_item.insert(
                    i,
                    Owed {
                        dest: u.dest,
                        target: u.target,
                        verb: u.verb,
                        title: u.title,
                        k,
                        m,
                    },
                );
            }
        }
    }
    for (dest, blocks) in said {
        // a message to SELF made only of this layer's own text is a notice
        let notice = dest == self_id.as_str();
        let b = born.get(&dest).copied().unwrap_or_default();
        deliver(
            &kernel,
            &self_id,
            &dest,
            &blocks.join("\n\n"),
            &client_id,
            b,
            notice,
            true,
        )
        .await;
    }
    if let Some(note) = again.filter(|_| !cut) {
        let block = batch.block("-", "-", "-", None, (1, 1, 0), &note);
        deliver(
            &kernel,
            &self_id,
            self_id.as_str(),
            &block,
            &client_id,
            own,
            true,
            false,
        )
        .await;
    }
    let batch = Arc::new(batch);
    for (i, item) in items.into_iter().enumerate() {
        let owed = by_item.remove(&i);
        let born = owed.as_ref().map_or(Born::default(), |o| {
            born.get(&o.dest).copied().unwrap_or_default()
        });
        let back = owed.as_ref().is_some_and(|o| o.dest == self_id.as_str());
        let reply = Reply {
            batch: Arc::clone(&batch),
            _asked: asked.clone().filter(|_| back),
            owed,
            born,
            deadline: deadlines[i].clone(),
            sent: payloads.get(i).cloned().unwrap_or_default(),
        };
        crate::life::owe(&kernel, &self_id, 1);
        let (k, r) = (Arc::clone(&kernel), reply.clone());
        let out = kernel
            .call(item, move |out| async move { r.take(&k, out).await })
            .await;
        if out.status != Status::Accepted {
            // REFUSED AT LAUNCH (the gate, the target): its reply is the refusal, now
            reply.take(&kernel, out).await;
        }
    }
    if let Some(reason) = stop_called.as_deref() {
        // THE MODEL STOPPED (#766, 1.8): the work cannot be done. Status `failed`,
        // `reason: gave_up`, the model's reason as `error`, the open inquiry closed with
        // it; the calls written beside it were dispatched above.
        give_up(&kernel, &self_id, &client_id, reason).await;
    }
    // nothing more from this agent now; the next message wakes it, an answer owed to an
    // inquiry it received included (#795, Q5).
}

/// One pass's routing, as each of its replies needs it.
struct Batch {
    self_id: AgentId,
    client_id: String,
    message_id: Option<i64>,
    token: String,
    cap: i64,
    /// The dialect the chat reads its replies in.
    dialect: &'static crate::dialect::Dialect,
    /// This agent's own incarnation, stops and clears when the routing decided: the
    /// chain a job its calls start belongs to.
    own: Born,
    /// The dispatched calls whose reply has not landed yet, by where the reply goes.
    /// Held from the count to the hand-over of the reply that says it, so the last reply
    /// handed over never says that one still runs.
    left: tokio::sync::Mutex<HashMap<String, usize>>,
}

impl Batch {
    /// ONE reply block, tagged — the ONE line a reply is known by, forever (in the
    /// store, in `recall` pages, and as the stub a stripped body leaves):
    /// `[reply to <pid> · <target> <verb> · "<title>" · ↑<answer> · k of M in batch <b> · N still running]`.
    #[allow(clippy::too_many_arguments)]
    fn block(
        &self,
        pid: &str,
        target: &str,
        verb: &str,
        title: Option<&str>,
        (k, m, left): (usize, usize, usize),
        body: &str,
    ) -> String {
        let batch = (m > 1).then_some((k, m, self.token.as_str(), left));
        let tag = header::reply_head(
            Grammar::shipped(),
            pid,
            (target, verb),
            title,
            self.message_id,
            batch,
        );
        format!("{tag}\n{body}")
    }
}

/// Where one dispatched call's reply goes, and its place in the batch.
#[derive(Clone)]
struct Owed {
    dest: String,
    target: String,
    verb: String,
    title: Option<String>,
    k: usize,
    m: usize,
}

/// One dispatched call, as its settle needs it.
#[derive(Clone)]
struct Reply {
    batch: Arc<Batch>,
    /// Held until the reply is on the agent's list, when it goes to the agent itself.
    _asked: Option<Arc<crate::life::Asked>>,
    /// Where the reply goes (`None`: `reply_to: null`, the row only).
    owed: Option<Owed>,
    born: Born,
    /// The deadline the call ran under, as the model is told it.
    deadline: String,
    /// What the call was sent: its target as the model wrote it, and its payload.
    sent: (String, Value),
}

impl Reply {
    /// THE CALL SETTLED: the reply is rendered and delivered to its `reply_to` as one
    /// message — an exec `start`'s when its job exited (#795). An ack of a message to an
    /// AI is stored without a wake (Q2). The call is no longer owed.
    async fn take(&self, kernel: &Arc<Kernel>, out: fantastic_kernel::Outcome) {
        // THE IMAGES OF A RECALLED ROW go on the reply row (#868): read from the row, never
        // carried in the answer the model or a caller sees
        if let Some(id) = self.image_recall(kernel, &out) {
            let me = self.batch.self_id.clone();
            // the row is in the head the chat holds: read there, the store is not asked; a
            // row older than the head (before a clear) is read from the store whole
            if let Some(head) = crate::memory::cached_head(&me, kernel) {
                if head
                    .iter()
                    .any(|r| r.get("id").and_then(Value::as_i64) == Some(id))
                {
                    let attached = images_of_row(&me, kernel, &head, id);
                    return self.settle(kernel, out, attached).await;
                }
            }
            let (this, k) = (self.clone(), Arc::clone(kernel));
            crate::steps::whole(
                &me,
                kernel,
                (this, out),
                move |(this, out), rows| async move {
                    match rows {
                        Ok(rows) => {
                            let attached = images_of_row(&this.batch.self_id, &k, &rows, id);
                            this.settle(&k, out, attached).await;
                        }
                        // the reply says so: it never says the images are in the message
                        Err(e) => {
                            let text = crate::model_format::fill(
                                crate::model_format::texts::RECALL_IMAGES_FAILED,
                                &[("id", &id.to_string()), ("error", &e.0)],
                            );
                            let failed = fantastic_kernel::Outcome::new(
                                out.pid,
                                Status::Errored,
                                json!({"error": text}),
                            );
                            this.settle(&k, failed, None).await;
                        }
                    }
                },
            )
            .await;
            return;
        }
        self.settle(kernel, out, None).await;
    }

    /// A `start` that started a job: the job is this pass's chain's, and its end message
    /// is judged by it ([`job_ended`]). The reply's `job_id` names it.
    fn note_job(&self, kernel: &Kernel, out: &fantastic_kernel::Outcome) {
        if out.status != Status::Completed
            || self.sent.1.get("type").and_then(Value::as_str) != Some("start")
        {
            return;
        }
        let Some(job) = out.result.get("job_id").and_then(Value::as_i64) else {
            return;
        };
        jobs(kernel).lock().expect("jobs poisoned").insert(
            (self.batch.self_id.as_str().to_string(), job),
            self.batch.own,
        );
    }

    /// The row id of a settled `recall` this agent made of its own rows (by id), read by
    /// the verb's declaration as the verb read it: a call form may write it as text.
    fn image_recall(&self, kernel: &Arc<Kernel>, out: &fantastic_kernel::Outcome) -> Option<i64> {
        let o = self.owed.as_ref()?;
        let me = self.batch.self_id.as_str();
        if o.verb != "recall" || o.target != me || out.status != Status::Completed {
            return None;
        }
        let schema = fantastic_kernel::typing::verb_schema(kernel, me, "recall", &Map::new())?;
        fantastic_kernel::typing::read_map(&schema, self.sent.1.as_object()?)
            .get("id")
            .and_then(Value::as_i64)
    }

    /// The reply is rendered and delivered, with the images of the row it recalled.
    async fn settle(
        &self,
        kernel: &Arc<Kernel>,
        out: fantastic_kernel::Outcome,
        attached: Option<crate::images::Attached>,
    ) {
        let me = &self.batch.self_id;
        self.note_job(kernel, &out);
        if let Some(o) = &self.owed {
            let body = self.render(kernel, &out, o);
            let pid = out.pid.map_or_else(|| "-".to_string(), |t| t.0.to_string());
            let mut left = self.batch.left.lock().await;
            let running = left.get_mut(&o.dest).map_or(0, |n| {
                *n = n.saturating_sub(1);
                *n
            });
            let text = self.batch.block(
                &pid,
                &o.target,
                &o.verb,
                o.title.as_deref(),
                (o.k, o.m, running),
                &body,
            );
            let ack = o.verb == "send" && out.status == Status::Completed && is_ack_text(&text);
            // THE AGENT'S OWN CLEAR: its reply is the first the new thread reads
            let mut born = self.born;
            if o.verb == "context_clear"
                && o.target == me.as_str()
                && o.dest == me.as_str()
                && out.status == Status::Completed
            {
                born.2 = crate::life::ends(kernel, me).1;
            }
            deliver_with(
                kernel,
                me,
                &o.dest,
                &text,
                &self.batch.client_id,
                born,
                false,
                !ack,
                attached,
            )
            .await;
        }
        crate::life::owe(kernel, me, -1);
    }

    /// The reply a model reads — INCLUDING an error: a call that failed silently is the
    /// one thing a model can never debug. Over the inline cap, the body is held in RAM
    /// under its pid and replaced by its ORIGIN line.
    fn render(&self, kernel: &Arc<Kernel>, out: &fantastic_kernel::Outcome, o: &Owed) -> String {
        let me = &self.batch.self_id;
        let pid = out.pid.map_or_else(|| "-".to_string(), |t| t.0.to_string());
        let mut shown = reply_as_text(out);
        // ANOTHER AGENT'S THINKING NEVER LANDS HERE: a peer's rows are read without it.
        // This agent's own read of its own rows keeps it.
        if o.target != me.as_str() {
            if let Some(clean) = crate::think::without_thinking_fields(&shown) {
                shown = std::borrow::Cow::Owned(clean);
            }
        }
        // A call that passed its deadline went to the dead letter: the sender is told
        // where, and how to resend or drop it.
        let dead_letter = out.status == Status::TimedOut && out.pid.is_some();
        if dead_letter {
            if let Some(obj) = shown.to_mut().as_object_mut() {
                obj.insert(
                    "error".to_string(),
                    json!(crate::REFUSALS.render(
                        "route.deadline",
                        &[
                            ("target", &o.target.to_string()),
                            ("deadline", &self.deadline),
                            ("pid", &pid.to_string()),
                        ],
                    )),
                );
            }
        }
        let pointed = point_to_docs(&o.target, &o.verb, &shown);
        let reply = pointed.as_ref().unwrap_or(&shown);
        let mut body = crate::tool_parse::render_reply(reply);
        // FULL ASYNC. A reply is DATA: over the inline cap it is held in RAM under its
        // pid and replaced by its digest + its ORIGIN line. A body is never persisted.
        if let Some(p) = out.pid {
            // THE LIMIT IS THE MODEL'S: measured on the text it would read
            let over =
                crate::context::reply_tokens(self.batch.dialect, &o.verb, reply) > self.batch.cap;
            if over {
                let size = body.chars().count();
                // a body over the cap alone is not held, and never put in the message
                let text = if crate::memory::store_reply(me, kernel, p.0, &body) {
                    crate::model_format::texts::BODY_HELD
                } else {
                    crate::model_format::texts::BODY_NOT_HELD
                };
                body = text
                    .replace("{size}", &size.to_string())
                    .replace(
                        "{cap_mb}",
                        &(crate::memory::HELD_BODIES_CAP / (1024 * 1024)).to_string(),
                    )
                    .replace("{pid}", &p.0.to_string())
                    .replace(
                        "{origin}",
                        &origin_line(&out.result, &o.target, &self.sent.1),
                    );
            }
        }
        if let Some(line) = fault_line(&shown) {
            body = format!("{line}\n{body}");
        }
        if o.verb == "send" && out.pid.is_some() && !dead_letter {
            let line =
                crate::REFUSALS.render("route.deadline_line", &[("deadline", &self.deadline)]);
            body = format!("{line}\n{body}");
        }
        body
    }
}

/// The line that says whose fault an error reply is, from its `reason` (the closed set
/// of `fantastic_kernel::refusal`): the caller's own call, or a call that did not get
/// through. A grant refusal, an unknown code or a reply with no `error` has none.
pub(crate) fn fault_line(reply: &Value) -> Option<String> {
    use fantastic_kernel::refusal as r;
    let o = reply.as_object()?;
    o.get("error")?;
    let reason = o.get("reason").and_then(Value::as_str)?;
    let caller = [
        r::MISSING_ARG,
        r::BAD_ARG,
        r::UNHANDLED,
        r::UNKNOWN_AGENT,
        r::NOT_FOUND,
        r::INVALID_META,
        r::EXISTS,
        r::NOT_HERE,
    ];
    let system = [
        r::NOT_CONNECTED,
        r::TRANSPORT_ERROR,
        r::TRANSPORT_CLOSED,
        r::TIMEOUT,
        r::STORE_REFUSED,
        r::DRAINING,
    ];
    let text = if caller.contains(&reason) {
        crate::model_format::texts::REPLY_FAULT_CALLER
    } else if system.contains(&reason) {
        crate::model_format::texts::REPLY_FAULT_SYSTEM
    } else {
        return None;
    };
    Some(text.trim_end().replace("{reason}", reason))
}

/// The images of row `id` among `rows`, for the reply row of its `recall`: none when the
/// row has none or the chat's model is not shown images.
pub(crate) fn images_of_row(
    me: &AgentId,
    kernel: &Arc<Kernel>,
    rows: &[crate::row::Row],
    id: i64,
) -> Option<crate::images::Attached> {
    if !crate::images::can(
        &crate::helpers::agent_meta(me, kernel),
        crate::images::NEEDS,
    ) {
        return None;
    }
    let row = rows
        .iter()
        .find(|r| r.get("id").and_then(Value::as_i64) == Some(id))?;
    Some(crate::images::Attached {
        parts: crate::images::parts_of(row)?.clone(),
        info: row["attributes"]["image"]
            .as_array()
            .cloned()
            .unwrap_or_default(),
    })
}

/// The route's default deadline for a call to an agent, in seconds. PRECEDENCE:
/// the call's own `timeout` (applied where the item is built) > the root
/// record's `send_timeout` (any finite positive number, no floor) > 600
/// ([`crate::constants::send_timeout_secs`]). The generation and held-wait
/// ceilings read the same field.
pub(crate) fn route_deadline(kernel: &Kernel) -> f64 {
    crate::constants::send_timeout_secs(kernel)
}

/// A CHAIN CUT BY A RESTART (#726). Everything is records: at its start the kernel
/// settled the calls the previous process left in flight as dead letters
/// ([`fantastic_kernel::executions::CutCall`]); the ones this agent's own tasks made
/// and the messages sent to it reach it here, at its boot, as ONE notice message of a
/// new chain. A call it made has an unknown outcome (it may have run; resend or drop
/// it); a message it held or was answering may have been answered, and its sender is
/// told by its own dead letter.
/// Never silent. A call made inside a dispatch (a pass's own store or provider call)
/// is the pass's plumbing, not the agent's work: the cut message that ran the pass
/// says it. An agent with messages stored and unread at the stop is told too, and one whose
/// last answer made calls of which nothing is stored (the kill came before they went out).
/// Nothing cut and nothing unread, nothing told (`None`).
pub(crate) fn cut_notice(
    kernel: &Arc<Kernel>,
    self_id: &AgentId,
    cut: &[fantastic_kernel::executions::CutCall],
    crate::life::Left { unread, unheard }: crate::life::Left,
) -> Option<String> {
    let me = self_id.as_str();
    // a call of its own that was cut is told below: the answer's calls had gone out
    let store = crate::memory::store_of(self_id, kernel).ok();
    let went = cut.iter().any(|c| {
        c.caller.as_deref() == Some(me)
            && c.verb.as_deref() != Some("complete")
            && store.as_ref().is_none_or(|s| s.as_str() != c.target)
    });
    let no_record = (unheard > 0 && !went).then(|| {
        crate::model_format::fill(
            crate::model_format::texts::RESTART_NO_RECORD,
            &[("n", &unheard.to_string())],
        )
    });
    let lines: Vec<String> = cut
        .iter()
        .filter_map(|c| {
            // A PASS'S OWN REQUEST is its plumbing, not the agent's work: the pass
            // re-runs over its unread messages (#795)
            if c.caller.as_deref() == Some(me) && c.verb.as_deref() == Some("complete") {
                return None;
            }
            let made = c.caller.as_deref() == Some(me) && c.task.is_some();
            let got = c.target == me && c.verb.as_deref() == Some("send");
            if made && c.target == me {
                Some(crate::REFUSALS.render("route.own_dead_letter", &[("id", &c.id.to_string())]))
            } else if made {
                let id = c.id.to_string();
                let head = header::reply_head(
                    Grammar::shipped(),
                    &id,
                    (&c.target, c.verb.as_deref().unwrap_or("?")),
                    None,
                    None,
                    None,
                );
                Some(crate::model_format::fill(
                    crate::model_format::texts::RESTART_NO_REPLY,
                    &[("head", &head), ("id", &id)],
                ))
            } else if got && c.caller.as_deref() != Some(me) {
                let extra = crate::model_format::fill(
                    crate::model_format::texts::RESTART_DEAD_LETTER,
                    &[("id", &c.id.to_string())],
                );
                let head = header::from_head(
                    Grammar::shipped(),
                    c.caller.as_deref().unwrap_or("operator"),
                    &[],
                    None,
                    None,
                    &[extra],
                );
                Some(crate::model_format::fill(
                    crate::model_format::texts::RESTART_CUT_TO_YOU,
                    &[("head", &head)],
                ))
            } else {
                None
            }
        })
        .collect();
    if lines.is_empty() {
        // no call was cut, but messages were stored and unread at the stop: told too
        let waiting = (unread > 0).then(|| {
            crate::model_format::fill(
                crate::model_format::texts::RESTART_UNREAD,
                &[("n", &unread.to_string())],
            )
        });
        let told: Vec<String> = no_record.into_iter().chain(waiting).collect();
        return (!told.is_empty()).then(|| told.join("\n"));
    }
    let text = crate::REFUSALS.render("route.restart", &[("lines", &lines.join("\n"))]);
    let told: Vec<String> = std::iter::once(text).chain(no_record).collect();
    Some(told.join("\n"))
}

/// One EMITTED thing, in emission order, the `units` tuple
/// `(dest, target, verb, item_index, body)`. `idx` links a dispatched call to its
/// outcome; `body` is pre-decided for the paths that never dispatch (a parse
/// error, a missing target, a missing payload, the `@body` guard, the binary
/// carrier).
struct Unit {
    dest: String,
    target: String,
    verb: String,
    idx: Option<usize>,
    body: Option<String>,
    /// The model's own one-sentence `<title>` for this call. It rides on the
    /// reply's tag and is what REMAINS once the body is stripped from the view,
    /// so it is the call's name forever.
    title: Option<String>,
}

/// A call that acts: anything but the notes `keep` and `line_summary` (#641, #709).
pub(crate) fn acting(call: &crate::tool_parse::ToolCall) -> bool {
    call.name != "keep" && call.name != crate::line_summary::CALL
}

/// Whether an answer (its internal text, thinking marked) acts: one terminated call in
/// its ANSWER that is not a note.
pub(crate) fn acts(text: &str) -> bool {
    calls_of(crate::grammar::Grammar::shipped(), text)
        .iter()
        .any(acting)
}

/// How many calls of an answer bring their reply back to the agent that wrote it.
pub(crate) fn awaited(me: &str, text: &str) -> usize {
    calls_of(crate::grammar::Grammar::shipped(), text)
        .iter()
        .filter(|c| !control(&c.name))
        .filter(|c| match c.arguments.get("reply_to") {
            None => true,
            Some(to) => to.as_str().is_some_and(|t| t == "self" || t == me),
        })
        .count()
}

/// Whether `name` is a control call, not a dispatch: every tool but `send` ends or answers
/// the chain, (`keep`) notes a reply for its fold, (`line_summary`) says in one line what
/// the chat does now, or (`stop`) ends the chain as failed with a reason. A call's name is
/// a tool id ([`crate::tool_parse::TOOLS`]); which tools a chat is offered is its grammar's
/// (#709), so no second list is kept here.
fn control(name: &str) -> bool {
    name != "send"
}

/// What the asker of an inquiry is told of a failed pass: the agent and why.
pub(crate) fn pass_failed(self_id: &AgentId, why: &str) -> String {
    crate::model_format::fill(
        crate::model_format::texts::PASS_FAILED,
        &[("agent", self_id.as_str()), ("reason", why)],
    )
}

/// The give-up tail: say so in the status and close the inquiry, telling the asker
/// the pass failed (the one wording of a failed pass).
pub(crate) async fn give_up(
    kernel: &Arc<Kernel>,
    self_id: &AgentId,
    client_id: &str,
    gave_up: &str,
) {
    let st = state_for(kernel, self_id);
    let mut detail = Map::new();
    detail.insert("reason".to_string(), json!("gave_up"));
    detail.insert("error".to_string(), json!(gave_up));
    emit_status(kernel, &st, self_id, client_id, "failed", detail).await;
    let mut body = Map::new();
    body.insert("error".to_string(), json!(pass_failed(self_id, gave_up)));
    close_inquiry(kernel, self_id.as_str(), client_id, body).await;
}

#[cfg(test)]
mod tests {

    /// #1154: an error reply says whose fault it is, from its `reason`: the caller's own
    /// call, or a call that did not get through; a grant refusal, an unknown code or no
    /// `error` has no line.
    #[test]
    fn an_error_reply_says_whose_fault_it_is() {
        let line = |v: serde_json::Value| super::fault_line(&v);
        let mine =
            line(serde_json::json!({"error": "x", "reason": "bad_arg", "arg": "command"})).unwrap();
        assert!(
            mine.starts_with("[your own call was wrong (bad_arg)"),
            "{mine}"
        );
        let theirs = line(serde_json::json!({"error": "x", "reason": "transport_error"})).unwrap();
        assert!(
            theirs.starts_with("[the call did not get through (transport_error)"),
            "{theirs}"
        );
        assert_eq!(
            line(serde_json::json!({"error": "x", "reason": "unauthorized"})),
            None
        );
        // every reason by its name on the wire, and the side it is on
        use crate::model_format::texts::{REPLY_FAULT_CALLER, REPLY_FAULT_SYSTEM};
        for (reason, side) in [
            ("missing_arg", Some(REPLY_FAULT_CALLER)),
            ("bad_arg", Some(REPLY_FAULT_CALLER)),
            ("unhandled", Some(REPLY_FAULT_CALLER)),
            ("unknown_agent", Some(REPLY_FAULT_CALLER)),
            ("not_found", Some(REPLY_FAULT_CALLER)),
            ("invalid_meta", Some(REPLY_FAULT_CALLER)),
            ("exists", Some(REPLY_FAULT_CALLER)),
            ("not_here", Some(REPLY_FAULT_CALLER)),
            ("not_connected", Some(REPLY_FAULT_SYSTEM)),
            ("transport_error", Some(REPLY_FAULT_SYSTEM)),
            ("transport_closed", Some(REPLY_FAULT_SYSTEM)),
            ("timeout", Some(REPLY_FAULT_SYSTEM)),
            ("store_refused", Some(REPLY_FAULT_SYSTEM)),
            ("draining", Some(REPLY_FAULT_SYSTEM)),
            ("limit", None),
            ("not_allowed", None),
        ] {
            assert_eq!(
                line(serde_json::json!({"error": "x", "reason": reason})),
                side.map(|t| t.trim_end().replace("{reason}", reason)),
                "{reason}"
            );
        }
        assert_eq!(line(serde_json::json!({"error": "x"})), None);
        assert_eq!(line(serde_json::json!({"reason": "bad_arg"})), None);
        assert_eq!(line(serde_json::json!("text")), None);
    }
    use super::*;

    /// #709 item 2: no second list of control calls is kept; every tool but `send` is one,
    /// `line_summary` included, whatever a chat is offered.
    #[test]
    fn every_tool_but_send_is_a_control_call() {
        for t in crate::tool_parse::TOOLS {
            assert_eq!(control(t), t != "send", "{t}");
        }
    }

    #[test]
    fn no_verb_error_is_quoted() {
        // `{target!r}`: the repr picks the quote and escapes the controls.
        assert!(no_verb_error("it's").starts_with("send to \"it's\" named"));
        assert!(no_verb_error("C:\\notes").starts_with("send to 'C:\\\\notes' named"));
        assert!(no_verb_error("tab\there").starts_with("send to 'tab\\there' named"));
    }

    /// A title written through `clean_title` reads back from its tag, under both sets.
    #[test]
    fn a_quoted_title_round_trips_through_the_tag() {
        for g in crate::grammar::sets::sets() {
            let title = clean_title(Some("say \"hi\" ] now")).unwrap();
            let head = header::reply_head(g, "5", ("notes", "read"), Some(&title), None, None);
            let t = header::reply(g, &head).expect("the tag reads back");
            assert_eq!(
                (t.title.as_deref(), t.verb.as_str(), t.end),
                (Some(title.as_str()), "read", head.len())
            );
        }
    }

    #[test]
    fn clean_title_is_stable() {
        // Runs of `]`/`\r`/`\n` collapse to ONE space, then the strip
        // (White_Space + `\x1c`–`\x1f`), then 140 CODE POINTS.
        assert_eq!(clean_title(Some("a]]\r\nb")), Some("a b".to_string()));
        assert_eq!(clean_title(Some("say \"hi\"")), Some("say  hi".to_string()));
        assert_eq!(
            clean_title(Some("  a \u{1c}")),
            Some("a".to_string()),
            "the information separators are stripped; a plain `trim()` leaves them"
        );
        // 150 family emoji cut to 140 CODE POINTS (not graphemes, not bytes).
        let long = "\u{1f468}".repeat(150);
        let cut = clean_title(Some(long.as_str())).unwrap();
        assert_eq!(cut.chars().count(), 140);
        // Strip-empty is no title at all.
        assert_eq!(clean_title(Some("\u{1d}\n")), None);
        assert_eq!(clean_title(None), None);
    }

    /// The model-facing strings are PROMPTS, not diagnostics: a model reads them
    /// and retries from them, and all four runtimes must say the same words. Pinned
    /// as LITERAL TEXT so "tidying" one of them shows up as a failing test rather
    /// than as silent cross-runtime drift.
    #[test]
    fn the_model_facing_error_strings_are_verbatim() {
        assert_eq!(
            no_target_error(),
            "no target_id, so nothing was dispatched — a send must name the AGENT \
             it goes to, as `target_id` in `routing`, and its verb, as `type` beside `routing`. \
             Send `kernel` the verb `reflect` for the list of agent ids."
        );
        assert_eq!(
            no_verb_error("totals"),
            "send to 'totals' named no verb, so nothing was dispatched. A call \
             names its verb as `type`, beside `routing`: `reflect` for one."
        );
        // The third is composed by the reader, which OWNS the wording (the resource text
        // `fault_no_target.txt`); what this asserts is that the router delivers THAT,
        // verbatim, with nothing reworded on the way through.
        let raw = r#"{"name":"send","arguments":{"routing":{"reply_to":"self"},"type":"reflect"}}"#;
        let read = crate::model_format::read::read(
            raw,
            crate::model_format::of(crate::model_format::DEFAULT),
        );
        let bad = read.bad.expect("one unreadable call is one report");
        assert!(
            bad.starts_with("[malformed call \u{2014} nothing ran] line 1, col 1:"),
            "head: {bad:?}"
        );
        let want = crate::tool_parse::from_call::keyed(
            crate::grammar::Grammar::shipped(),
            crate::model_format::texts::FAULT_NO_TARGET,
            &[],
        );
        assert!(bad.contains(&want), "verbatim sentence: {bad:?}");
    }

    /// `target` is accepted beside `target_id`: an absent `target_id` yields to
    /// `target`, a present one of any shape does not (a non-string one earns the
    /// shape error instead of being silently re-read).
    #[test]
    fn target_fallthrough_is_absence_only() {
        let f = |v: Value| {
            let obj = v.as_object().unwrap().clone();
            let chosen: Option<&Value> = obj.get("target_id").or_else(|| obj.get("target"));
            chosen
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        };
        assert_eq!(f(json!({"target_id": "a"})), Some("a".to_string()));
        assert_eq!(f(json!({"target": " b "})), Some("b".to_string()));
        assert_eq!(f(json!({"target_id": "", "target": "b"})), None);
        assert_eq!(f(json!({"target_id": 7, "target": "b"})), None);
        assert_eq!(f(json!({"reply_to": "self"})), None);
    }

    /// `render_reply`: a reply dict holding bytes renders them decoded
    /// utf-8 (replace) AT THEIR KEY — any verb's, `read_stream`'s `bytes`
    /// included; a reply with no body renders as it is.
    #[test]
    fn a_reply_body_reads_as_utf8_text_at_its_slot() {
        use fantastic_kernel::outcome::{Outcome, Status};
        use fantastic_kernel::{Blob, Step};
        let read = Outcome::new(
            None,
            Status::Completed,
            json!({"path": "a.txt", "offset": 0, "bytes": null, "eof": true}),
        )
        .with_body(Some(Blob::key(
            "bytes",
            b"line one\nline \xff two".to_vec(),
        )));
        assert_eq!(
            crate::tool_parse::render_reply(&reply_as_text(&read)),
            "{\"path\":\"a.txt\",\"offset\":0,\"bytes\":\"line one\\nline \u{fffd} two\",\"eof\":true}"
        );
        let nested = Outcome::new(
            None,
            Status::Completed,
            json!({"seq": 3, "out": {"chunk": null}}),
        )
        .with_body(Some(Blob::new(
            vec![Step::from("out"), Step::from("chunk")],
            b"red".to_vec(),
        )));
        assert_eq!(
            *reply_as_text(&nested),
            json!({"seq": 3, "out": {"chunk": "red"}})
        );
        let plain = Outcome::new(None, Status::Completed, json!({"seq": 3}));
        assert_eq!(*reply_as_text(&plain), json!({"seq": 3}));
    }
}
