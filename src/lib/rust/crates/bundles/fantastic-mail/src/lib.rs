//! mail — a mailbox as an agent (issue #697): IMAP read, SMTP send, over allowlists.
//!
//! The record names the servers (`imap`, `smtp`), where the login lives
//! (`credentials: {store, ref}`, fields `username` and `password`; read from the
//! store at every use, never kept) and what the agent may touch: the folders it may
//! read (`mailboxes`) and the recipients it may mail (`send_allow`); an empty list
//! allows nothing.
//!
//! `tls: false` (the clear text of a test or local server) is allowed only for a loopback
//! host (`127.0.0.1`, `::1`, `localhost`): a remote host with it is refused before any
//! connection. One `credentials` ref may be bound to both server hosts in the store.
//!
//! `fetch` returns an attachment's bytes (base64) when its `attachment` argument names
//! one, up to 1 MiB (1048576 bytes); a larger one is refused.
//!
//! `list`, `fetch` read; `mark` and `send` write (the kernel's call rows record them).
//! `send` never sends on its own say: it holds an inquiry (confirm) showing the
//! recipients, subject and text, and sends only when a person answers yes through
//! `answer_inquiry`; on no it sends nothing and replies `{sent: false}`. A person is the
//! operator, or whoever answers on this agent's own page (the socket opened on this agent,
//! [`inquiry::answering_page`]): an answer made by any agent (the asker included), over
//! another wire or on another agent's page is refused and the inquiry stays open. The page
//! is known by its socket alone, so any program that opens that socket itself counts as the
//! person. The recent sends are kept in memory only: they are gone at restart.
//!
//! Provider sign-in (OAuth, XOAUTH2) is not built here: it waits for the OAuth piece
//! shared with MCP authorization (#690). The login is read as one [`Login`]; a token
//! becomes a second variant beside the password, with no change to the record.

#![deny(missing_docs)]

mod imap;
pub mod record;
mod smtp;
#[cfg(test)]
mod test_servers;
pub mod verbs;

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use fantastic_ai::credentials::key_reader;
use fantastic_ai::steps::Settle;
use fantastic_kernel::bundle::{BundleError, Handler, Reply};
use fantastic_kernel::inquiry::{self, Answer, Inquiry, Kind};
use fantastic_kernel::refusal::{self as rf, refusal};
use fantastic_kernel::{current_origin, AgentId, Asker, Kernel, TaskId};
use serde_json::{json, Map, Value};

use crate::imap::Fail;
use crate::record::Endpoint;

/// `handler_module` key under which this bundle registers.
pub const HANDLER_MODULE: &str = "mail.tools";

const NAME: &str = "mail";
const MAN: &str = include_str!("res/man.txt");

/// The most recent sends the renderer shows (kept in memory, since start).
const RECENT: usize = 20;
/// The agent's renderer (an ES module, `export function mount(ctx)`): the account, its
/// mailboxes' unseen counts, the sends waiting for the person and the recent sends; it
/// re-reads on what the agent publishes (`ctx.agent.on`).
const RENDERER: &str = include_str!("mail_renderer.js");
/// How an account signs in. Only the password (or app password) is built; a provider
/// token (XOAUTH2) is the second variant, once #690's OAuth piece exists.
enum Login {
    Password { username: String, password: String },
}

impl Login {
    fn username(&self) -> &str {
        match self {
            Login::Password { username, .. } => username,
        }
    }
    fn secret(&self) -> &str {
        match self {
            Login::Password { password, .. } => password,
        }
    }
}

/// One mail that was sent.
#[derive(Clone)]
struct Sent {
    to: Vec<String>,
    subject: String,
    ts: f64,
    approved_by: Option<String>,
    message_id: String,
}

/// A `send` that asked and deferred its settle (#795): nothing waits on the
/// person; the answer settles it, as a message to its caller.
struct Pending {
    pid: TaskId,
    args: verbs::Send,
}

/// Where the person answered, as a sent mail shows it (`approved_by`).
#[derive(Clone, Copy)]
enum By {
    Operator,
    MailPage,
}

impl By {
    fn text(self) -> &'static str {
        match self {
            By::Operator => "operator",
            By::MailPage => REFUSALS.text("on_mail_page"),
        }
    }
}

/// The mail bundle: the sends waiting for an answer, and the recent sends, per agent.
#[derive(Default, Clone)]
pub struct MailBundle {
    slots: Arc<Mutex<HashMap<(String, i64), Pending>>>,
    sent: Arc<Mutex<HashMap<String, VecDeque<Sent>>>>,
    counter: Arc<AtomicU64>,
}

fn meta(kernel: &Kernel, id: &AgentId) -> Map<String, Value> {
    kernel
        .resolve_target(id.as_str())
        .map(|e| e.record().meta.clone())
        .unwrap_or_default()
}

fn failed(f: Fail) -> Value {
    refusal(f.reason, f.message)
}

fn endpoint(m: &Map<String, Value>, field: &str, id: &AgentId) -> Result<Endpoint, Value> {
    let Some(v) = m.get(field).filter(|v| !v.is_null()) else {
        let mut r = refusal(
            rf::MISSING_ARG,
            REFUSALS.render("no_field", &[("id", &id.to_string()), ("field", field)]),
        );
        rf::with(&mut r, "arg", json!(field));
        return Err(r);
    };
    let ep: Endpoint = serde_json::from_value(v.clone()).map_err(|e| {
        let mut r = refusal(
            rf::BAD_ARG,
            REFUSALS.render(
                "malformed",
                &[
                    ("id", &id.to_string()),
                    ("field", field),
                    ("e", &e.to_string()),
                ],
            ),
        );
        rf::with(&mut r, "arg", json!(field));
        r
    })?;
    let host = ep
        .host
        .trim_matches(|c| c == '[' || c == ']')
        .to_ascii_lowercase();
    if ep.tls == Some(false) && !["127.0.0.1", "::1", "localhost"].contains(&host.as_str()) {
        let mut r = refusal(
            rf::BAD_ARG,
            REFUSALS.render("tls_false", &[("id", &id.to_string()), ("field", field)]),
        );
        rf::with(&mut r, "arg", json!(field));
        return Err(r);
    }
    Ok(ep)
}

fn list_of(m: &Map<String, Value>, field: &str) -> Vec<String> {
    m.get(field)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// The login for `host`, read from the credential store now — one call to the store,
/// A STEP (#795): `next` gets it, or the refusal.
async fn read_login<R, F, Fut>(id: &AgentId, kernel: &Arc<Kernel>, host: &str, rec: R, next: F)
where
    R: Send + 'static,
    F: FnOnce(R, Result<Login, Value>) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let me = id.clone();
    key_reader(id, kernel, NAME, true)
        .read_fields(host, &["username", "password"], rec, move |rec, r| {
            let login = match r {
                Ok(Some(mut v)) if v.len() == 2 => {
                    let password = v.remove(1);
                    Ok(Login::Password {
                        username: v.remove(0),
                        password,
                    })
                }
                Ok(_) => Err(refusal(
                    rf::UNAUTHORIZED,
                    REFUSALS.render("no_login", &[("me", &me.to_string())]),
                )),
                Err(e) => Err(refusal(rf::UNAUTHORIZED, e.0)),
            };
            next(rec, login)
        })
        .await;
}

/// A step's continuation that takes the outcome of a mail verb.
type Done = Box<dyn FnOnce(Value) -> futures_util::future::BoxFuture<'static, ()> + Send>;

fn mailbox_allowed(allowed: &[String], mailbox: &str) -> bool {
    allowed.iter().any(|a| {
        a == mailbox || (a.eq_ignore_ascii_case("INBOX") && mailbox.eq_ignore_ascii_case("INBOX"))
    })
}

fn recipient_allowed(allowed: &[String], to: &str) -> bool {
    let to = to.to_ascii_lowercase();
    allowed.iter().any(|a| {
        let a = a.to_ascii_lowercase();
        let domain = a.trim_start_matches('@');
        if a.contains('@') && !a.starts_with('@') {
            to == a
        } else {
            to.rsplit_once('@').is_some_and(|(_, d)| d == domain)
        }
    })
}

fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

fn gate_mailbox(id: &AgentId, m: &Map<String, Value>, mailbox: &str) -> Result<(), Value> {
    if mailbox_allowed(&list_of(m, "mailboxes"), mailbox) {
        return Ok(());
    }
    let mut r = refusal(
        rf::NOT_ALLOWED,
        REFUSALS.render(
            "mailbox_not_allowed",
            &[
                ("id", &id.to_string()),
                ("mailbox", &format!("{mailbox:?}")),
            ],
        ),
    );
    rf::with(&mut r, "arg", json!("mailbox"));
    Err(r)
}

impl MailBundle {
    /// A read (`list`, `fetch`, `mark`): the login read (a step), then the IMAP session,
    /// the agent's own I/O under this execution; `settle` settles it. A mark that took
    /// is published on the agent's inbox (`marked`).
    async fn read(&self, id: &AgentId, kernel: &Arc<Kernel>, op: Read, settle: Settle) {
        let m = meta(kernel, id);
        let mailbox = match &op {
            Read::List(a) => &a.mailbox,
            Read::Fetch(a) => &a.mailbox,
            Read::Mark(a) => &a.mailbox,
        };
        if let Err(r) = gate_mailbox(id, &m, mailbox) {
            return settle.reply(r);
        }
        let ep = match endpoint(&m, "imap", id) {
            Ok(ep) => ep,
            Err(r) => return settle.reply(r),
        };
        let (owner, k) = (id.clone(), Arc::clone(kernel));
        let host = ep.host.clone();
        read_login(
            id,
            kernel,
            &host,
            (op, ep, settle),
            move |(op, ep, settle), login| async move {
                let login = match login {
                    Ok(l) => l,
                    Err(r) => return settle.reply(r),
                };
                let forker = settle.forker();
                forker.run(&owner.clone(), "read", async move {
                    let out = imap_read(&ep, &login, &op).await.unwrap_or_else(|e| e);
                    if let Read::Mark(a) = &op {
                        if out.get("error").is_none() {
                            k.emit(
                                &owner,
                                json!({"type": "marked", "mailbox": a.mailbox, "uid": a.uid}),
                            )
                            .await;
                        }
                    }
                    settle.reply(out);
                });
            },
        )
        .await;
    }

    /// `send`: the allowlist, the login read before a person is asked (a step), then
    /// the inquiry; the person's answer settles the call later (nothing waits on them).
    async fn send(&self, id: &AgentId, kernel: &Arc<Kernel>, a: verbs::Send, settle: Settle) {
        let m = meta(kernel, id);
        let allow = list_of(&m, "send_allow");
        if let Some(bad) = a.to.iter().find(|t| !recipient_allowed(&allow, t)) {
            let mut r = refusal(
                rf::NOT_ALLOWED,
                REFUSALS.render(
                    "recipient_not_allowed",
                    &[("id", &id.to_string()), ("bad", &format!("{bad:?}"))],
                ),
            );
            rf::with(&mut r, "arg", json!("to"));
            return settle.reply(r);
        }
        let smtp = match endpoint(&m, "smtp", id) {
            Ok(ep) => ep,
            Err(r) => return settle.reply(r),
        };
        let (me, aid, k) = (self.clone(), id.clone(), Arc::clone(kernel));
        // who asked, for the question: the login's step has no origin of its own
        let asker = Asker::current();
        // the login must be readable before a person is asked
        read_login(
            id,
            kernel,
            &smtp.host,
            (a, settle),
            move |(a, settle), login| async move {
                if let Err(r) = login {
                    return settle.reply(r);
                }
                // ask; the answer settles this call later (nothing waits on the person)
                let text = REFUSALS.render(
                    "send_question",
                    &[
                        ("to", &a.to.join(", ")),
                        ("subject", &a.subject),
                        ("text", &a.text),
                    ],
                );
                // the inquiry is held under this call's execution: its pid is the `re`; the
                // mail agent asks for itself, so its own id is the client the answer names
                let ask = inquiry::ask_for(
                    &aid,
                    asker.as_ref(),
                    Inquiry {
                        text,
                        kind: Kind::Confirm,
                        options: None,
                        request_id: None,
                        reply_client_id: aid.0.clone(),
                    },
                    &k,
                );
                let Some(pid) = settle.pid() else {
                    return settle.reply(ask.await);
                };
                // ended while the login was read: nobody is asked
                if !k.tasks.contains(&pid) {
                    return;
                }
                // waiting before the question shows, so an answer always finds it
                let key = (aid.0.clone(), pid.0);
                let slots = || me.slots.lock().expect("slots poisoned");
                slots().insert(key.clone(), Pending { pid, args: a });
                let asked = fantastic_kernel::CURRENT_TASK.scope(pid, ask).await;
                if fantastic_kernel::is_refused(&asked) {
                    slots().remove(&key);
                    return settle.reply(asked);
                }
                // ended while it asked: the question goes too
                let ended = !slots().contains_key(&key);
                if ended {
                    let _ = inquiry::close(&aid, pid.0, &k).await;
                }
            },
        )
        .await;
    }

    /// The person answered a `send`: on yes, sign in (the logins read, steps), send and
    /// record it (the agent's inbox is told `sent`); on no, `{sent: false}`. `done` gets
    /// the outcome.
    async fn decided(
        &self,
        id: AgentId,
        kernel: Arc<Kernel>,
        a: verbs::Send,
        yes: Option<By>,
        done: Done,
    ) {
        let Some(by) = yes else {
            return done(json!({"sent": false})).await;
        };
        let m = meta(&kernel, &id);
        let smtp = match endpoint(&m, "smtp", &id) {
            Ok(ep) => ep,
            Err(r) => return done(r).await,
        };
        let me = self.clone();
        let (aid, k) = (id.clone(), Arc::clone(&kernel));
        // approved: sign in now, and thread the reply
        let host = smtp.host.clone();
        read_login(
            &id,
            &kernel,
            &host,
            (a, done),
            move |(a, done), login| async move {
                let login = match login {
                    Ok(l) => l,
                    Err(r) => return done(r).await,
                };
                let Some(uid) = a.reply_to_uid else {
                    return me.deliver(&aid, &k, &smtp, &login, a, None, by, done).await;
                };
                let m = meta(&k, &aid);
                let Some(first) = list_of(&m, "mailboxes").into_iter().next() else {
                    return done(refusal(
                        rf::NOT_ALLOWED,
                        REFUSALS.render("reply_needs_mailbox", &[("aid", &aid.to_string())]),
                    ))
                    .await;
                };
                let ep = match endpoint(&m, "imap", &aid) {
                    Ok(ep) => ep,
                    Err(r) => return done(r).await,
                };
                let (aid2, k2) = (aid.clone(), Arc::clone(&k));
                read_login(
                    &aid,
                    &k,
                    &ep.host.clone(),
                    (a, done, login),
                    move |(a, done, login), il| async move {
                        let il = match il {
                            Ok(l) => l,
                            Err(r) => return done(r).await,
                        };
                        let thread = async {
                            let mut s = imap::open(
                                &ep.host,
                                ep.port,
                                ep.tls.unwrap_or(true),
                                il.username(),
                                il.secret(),
                            )
                            .await
                            .map_err(failed)?;
                            let t =
                                imap::thread_of(&mut s, &ep.host, il.secret(), &first, uid).await;
                            imap::close(s).await;
                            t.map_err(failed)
                        }
                        .await;
                        match thread {
                            Ok(t) => {
                                me.deliver(&aid2, &k2, &smtp, &login, a, Some(t), by, done)
                                    .await
                            }
                            Err(r) => done(r).await,
                        }
                    },
                )
                .await;
            },
        )
        .await;
    }

    /// The approved mail sent over SMTP (its own I/O), recorded and published.
    #[allow(clippy::too_many_arguments)]
    async fn deliver(
        &self,
        id: &AgentId,
        kernel: &Arc<Kernel>,
        smtp: &Endpoint,
        login: &Login,
        a: verbs::Send,
        thread: Option<(String, Vec<String>)>,
        by: By,
        done: Done,
    ) {
        let domain = login
            .username()
            .rsplit_once('@')
            .map_or("localhost", |(_, d)| d);
        let message_id = format!(
            "{:x}.{}.{}@{domain}",
            (now() * 1e6) as u64,
            std::process::id(),
            self.counter.fetch_add(1, Ordering::Relaxed)
        );
        let out = smtp::Outgoing {
            from: login.username(),
            to: &a.to,
            subject: &a.subject,
            text: &a.text,
            message_id: &message_id,
            in_reply_to: thread.as_ref().map(|(i, r)| (i.as_str(), r.as_slice())),
        };
        if let Err(f) = smtp::send(
            &smtp.host,
            smtp.port,
            smtp.tls.unwrap_or(true),
            login.username(),
            login.secret(),
            out,
        )
        .await
        {
            return done(failed(f)).await;
        }
        {
            let mut sent = self.sent.lock().expect("sent poisoned");
            let q = sent.entry(id.0.clone()).or_default();
            q.push_back(Sent {
                to: a.to.clone(),
                subject: a.subject.clone(),
                ts: now(),
                approved_by: Some(by.text().to_string()),
                message_id: message_id.clone(),
            });
            while q.len() > RECENT {
                q.pop_front();
            }
        }
        kernel
            .emit(
                id,
                json!({"type": "sent", "message_id": message_id, "to": a.to}),
            )
            .await;
        done(json!({"sent": true, "message_id": message_id, "to": a.to})).await;
    }

    /// The person's answer to a `send`'s question: the question closes, the send goes on
    /// and settles its own call, and the person is answered what became of the mail —
    /// `{answered, asker}` with the send's result, or its refusal.
    async fn answer(
        &self,
        id: &AgentId,
        kernel: &Arc<Kernel>,
        a: verbs::AnswerInquiry,
        person: Settle,
    ) {
        // Approval is a person's: an operator send has no origin agent, and an answer given
        // on this agent's own page is noted as that page's. Any agent (the asker, another
        // AI) answering is refused, and the inquiry stays open.
        let by = match current_origin() {
            None => Ok(By::Operator),
            Some(_) if inquiry::answering_page(kernel).await.as_ref() == Some(id) => {
                Ok(By::MailPage)
            }
            Some(who) => Err(who),
        };
        let by = match by {
            Ok(by) => by,
            Err(who) => {
                let mut r = refusal(
                    rf::NOT_ALLOWED,
                    REFUSALS.render(
                        "only_a_person",
                        &[("id", &id.to_string()), ("who", &who.to_string())],
                    ),
                );
                rf::with(&mut r, "arg", json!("re"));
                return person.reply(r);
            }
        };
        let re = a.re;
        let yes = match &a.answer {
            Answer::Flag(b) => *b,
            other => other.text().eq_ignore_ascii_case("yes"),
        };
        let asker = match inquiry::close(id, re, kernel).await {
            Ok(q) => q.asker,
            Err(r) => return person.reply(r),
        };
        let waiting = self
            .slots
            .lock()
            .expect("slots poisoned")
            .remove(&(id.0.clone(), re));
        // its send is gone (a restart): nothing to approve
        let Some(p) = waiting else {
            let mut r = refusal(
                rf::NOT_FOUND,
                REFUSALS.render(
                    "send_ended",
                    &[("id", &id.to_string()), ("re", &re.to_string())],
                ),
            );
            rf::with(&mut r, "arg", json!("re"));
            return person.reply(r);
        };
        let (me, k, aid) = (self.clone(), Arc::clone(kernel), id.clone());
        let k2 = Arc::clone(&k);
        let done: Done = Box::new(move |res| {
            Box::pin(async move {
                let status = if fantastic_kernel::is_refused(&res) {
                    fantastic_kernel::Status::Errored
                } else {
                    fantastic_kernel::Status::Completed
                };
                let mut told = res.clone();
                k2.settle_deferred(
                    p.pid,
                    fantastic_kernel::Outcome::new(Some(p.pid), status, res),
                );
                if status == fantastic_kernel::Status::Completed {
                    told["answered"] = json!(re);
                    told["asker"] = json!(asker);
                }
                person.reply(told);
            })
        });
        // The mail agent's own work, not a part of this answer's call: the person's call
        // ending must not cut an approved mail and leave its send unsettled.
        fantastic_kernel::spawn_inherit(async move {
            let k2 = Arc::clone(&k);
            k2.spawn_task(&aid.clone(), "send", async move {
                me.decided(aid, k, p.args, yes.then_some(by), done).await;
            });
        });
    }

    fn reflect(&self, id: &AgentId, kernel: &Arc<Kernel>, account: Option<String>) -> Value {
        let m = meta(kernel, id);
        let recent: Vec<Value> = self
            .sent
            .lock()
            .expect("sent poisoned")
            .get(&id.0)
            .map(|q| {
                q.iter()
                    .map(|s| json!({"to": s.to, "subject": s.subject, "ts": s.ts, "approved_by": s.approved_by, "message_id": s.message_id}))
                    .collect()
            })
            .unwrap_or_default();
        let has_login = m.get("credentials").is_some_and(|c| !c.is_null());
        json!({
            "id": id.0,
            "sentence": MAN,
            "account": account,
            "login": if has_login { json!("password") } else { Value::Null },
            "imap": m.get("imap").cloned().unwrap_or(Value::Null),
            "smtp": m.get("smtp").cloned().unwrap_or(Value::Null),
            "mailboxes": list_of(&m, "mailboxes"),
            "send_allow": list_of(&m, "send_allow"),
            "open": inquiry::open_count(kernel, id),
            "recent_sends": recent,
        })
    }
}

enum Read {
    List(verbs::List),
    Fetch(verbs::Fetch),
    Mark(verbs::Mark),
}

/// One IMAP session for a read: sign in, the read, sign out.
async fn imap_read(ep: &Endpoint, login: &Login, op: &Read) -> Result<Value, Value> {
    let pass = login.secret();
    let mut s = imap::open(
        &ep.host,
        ep.port,
        ep.tls.unwrap_or(true),
        login.username(),
        pass,
    )
    .await
    .map_err(failed)?;
    let out = match op {
        Read::List(a) => {
            imap::list(
                &mut s,
                &ep.host,
                pass,
                &a.mailbox,
                a.unseen.unwrap_or(false),
                a.since.as_deref(),
                a.limit.unwrap_or(20) as usize,
            )
            .await
        }
        Read::Fetch(a) => {
            imap::fetch(
                &mut s,
                &ep.host,
                pass,
                &a.mailbox,
                a.uid,
                a.attachment.as_deref(),
            )
            .await
        }
        Read::Mark(a) => {
            if a.seen.is_none() && a.flag.is_none() {
                Err(Fail::new(rf::MISSING_ARG, REFUSALS.text("mark_needs")))
            } else {
                imap::mark(&mut s, &ep.host, pass, &a.mailbox, a.uid, a.seen, a.flag).await
            }
        }
    };
    imap::close(s).await;
    out.map_err(failed)
}

#[async_trait]
impl Handler for MailBundle {
    type Call = verbs::Call;

    fn name(&self) -> &str {
        NAME
    }

    fn man(&self) -> &'static str {
        MAN
    }

    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        verbs::VERBS
    }

    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        &record::RECORD
    }

    /// The mailboxes, the waiting sends and the recent ones (`mail_renderer.js`).
    fn renderer(&self, _record: &Map<String, Value>) -> Option<String> {
        Some(RENDERER.to_string())
    }

    /// A deferred `send` cancelled (its deadline, `cancel`): nothing is sent, and its
    /// question closes.
    async fn on_cancel(
        &self,
        agent_id: &AgentId,
        task_id: &TaskId,
        kernel: &Arc<Kernel>,
    ) -> Result<(), BundleError> {
        let waited = self
            .slots
            .lock()
            .expect("slots poisoned")
            .remove(&(agent_id.0.clone(), task_id.0));
        if waited.is_some() {
            // not open yet: the `send` that is asking closes it
            let _ = inquiry::close(agent_id, task_id.0, kernel).await;
        }
        Ok(())
    }

    async fn handle(
        &self,
        agent_id: &AgentId,
        call: Self::Call,
        kernel: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        use verbs::Call;
        // THE VERBS THAT READ THE LOGIN settle by their steps (#795): the read is a call
        // to the credential store
        let out = match call {
            Call::Reflect(_) => {
                let m = meta(kernel, agent_id);
                let ep = match (m.get("imap"), m.get("credentials")) {
                    (Some(_), Some(_)) => endpoint(&m, "imap", agent_id).ok(),
                    _ => None,
                };
                let Some(ep) = ep else {
                    return Ok(Some(self.reflect(agent_id, kernel, None)));
                };
                let settle = fantastic_ai::steps::deferred(kernel);
                let (me, aid, k) = (self.clone(), agent_id.clone(), Arc::clone(kernel));
                read_login(
                    agent_id,
                    kernel,
                    &ep.host,
                    settle,
                    move |settle, login| async move {
                        let account = login.ok().map(|l| l.username().to_string());
                        settle.reply(me.reflect(&aid, &k, account));
                    },
                )
                .await;
                return Ok(None);
            }
            // WHAT CHANGED, PUBLISHED on the agent's own inbox: `marked {mailbox, uid}` after a
            // mark, `sent {message_id, to}` after a sent mail — its renderer re-reads that box's
            // count and the recent sends on these, never on a copy of a call
            Call::List(a) => Read::List(a),
            Call::Fetch(a) => Read::Fetch(a),
            Call::Mark(a) => Read::Mark(a),
            Call::Send(a) => {
                self.send(agent_id, kernel, a, fantastic_ai::steps::deferred(kernel))
                    .await;
                return Ok(None);
            }
            Call::Inquiries(a) => return Ok(Some(inquiry::list(agent_id, &a, kernel))),
            Call::AnswerInquiry(a) => {
                self.answer(agent_id, kernel, a, fantastic_ai::steps::deferred(kernel))
                    .await;
                return Ok(None);
            }
        };
        self.read(agent_id, kernel, out, fantastic_ai::steps::deferred(kernel))
            .await;
        Ok(None)
    }
}

#[cfg(test)]
mod tests;

/// The descriptions of this crate's verb and record schemas, by key (#760).
pub(crate) static SCHEMA_TEXTS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/schema.txt"));

/// This crate's refusal and error texts, by key (#760).
pub(crate) static REFUSALS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/refusals.txt"));
