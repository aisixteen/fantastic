//! ONE COMMAND, EXECUTED. The bridge between what a key wanted and what the
//! kernel does.
//!
//! Each command runs in its own task holding an `Arc<Host>`, so a long pass and a
//! fast tree read never queue behind each other, and the render loop awaits none
//! of it.
//!
//! Reads never act: tasks and the tree are field accesses; an agent's rows are a
//! `read` on the memory store made as the OPERATOR, its admin (`Host::rows`).
//! There is no cursor to get wrong.
//!
//! THE PERSON'S ACTS GO THROUGH THE TUI'S CHANNEL (#1260): a message (`send`, an answer
//! with `re` included) and the keys typed into a terminal (`write`) are handed in to the
//! channel agent (`tui_channel.tools`, found by its bundle), which sends each onward as
//! itself, gated by its own lines: a chat reads the message under `[from <channel> · re N]`.
//! The shell's own work stays the operator's (the person is outside the kernel, #1270): its
//! reads and views, the raw verb console, a terminal's attach and its stream housekeeping.

use std::sync::Arc;

use serde_json::{json, Value};
use tokio::sync::mpsc;

use crate::ev::{Cmd, Ev, Got};
use fantastic_host::cps::done;
use fantastic_host::Host;

pub struct Runner {
    host: Arc<Host>,
    tx: mpsc::Sender<Ev>,
    /// One forwarding task per watched agent, so `Unwatch` can stop it.
    watches: std::sync::Mutex<std::collections::HashMap<String, tokio::task::JoinHandle<()>>>,
    /// The typed writes waiting per agent ([`Runner::type_in`]).
    typing: std::sync::Mutex<std::collections::HashMap<String, Typist>>,
}

/// One agent's typed writes: the ones waiting, and whether one is out.
#[derive(Default)]
struct Typist {
    queue: std::collections::VecDeque<Cmd>,
    busy: bool,
}

/// Spawn the runner. Returns the sender a key handler pushes into.
pub fn spawn(host: Arc<Host>, tx: mpsc::Sender<Ev>) -> mpsc::Sender<Cmd> {
    // Deep enough that a burst of keys never blocks the render loop; bounded so a
    // wedged handler applies backpressure instead of growing without limit.
    let (ctx, mut crx) = mpsc::channel::<Cmd>(256);
    let r = Arc::new(Runner {
        host,
        tx,
        watches: Default::default(),
        typing: Default::default(),
    });
    tokio::spawn(async move {
        while let Some(cmd) = crx.recv().await {
            if matches!(cmd, Cmd::Quit) {
                break;
            }
            if matches!(cmd, Cmd::Typed { .. }) {
                Runner::type_in(&r, cmd);
                continue;
            }
            let r = Arc::clone(&r);
            tokio::spawn(async move { r.one(cmd).await });
        }
    });
    ctx
}

impl Runner {
    /// KEYSTROKES ARE ORDERED. Every other command runs in its own task, but the
    /// `write`s to one agent go one at a time, or typed text arrives shuffled
    /// (measured: `echo` → `eh ci7h`). The kernel orders no calls (#795), so each
    /// write is sent when the previous one SETTLED: chained on its settle, nothing
    /// waits for it.
    fn type_in(r: &Arc<Self>, cmd: Cmd) {
        let Cmd::Typed { target, .. } = &cmd else {
            return;
        };
        let first = {
            let mut typing = r.typing.lock().expect("typing poisoned");
            let t = typing.entry(target.to_string()).or_default();
            if t.busy {
                t.queue.push_back(cmd);
                None
            } else {
                t.busy = true;
                Some(cmd)
            }
        };
        if let Some(cmd) = first {
            let r = Arc::clone(r);
            tokio::spawn(async move { Runner::write(r, cmd).await });
        }
    }

    /// One typed write; its settle (or its launch's refusal) sends the agent's next one.
    async fn write(r: Arc<Self>, cmd: Cmd) {
        let Cmd::Typed {
            target,
            job_id,
            data,
        } = &cmd
        else {
            return;
        };
        let payload = json!({"type":"write","job_id":job_id,"data":data});
        let (tx, what, to) = (r.tx.clone(), cmd.what(), target.clone());
        let next = Arc::clone(&r);
        by_channel(&r.host, target, payload, move |out| async move {
            let key = to.to_string();
            settled(tx, what, to, false, out).await;
            Runner::typed(&next, &key);
        })
        .await;
    }

    /// A typed write to `target` settled: its next one goes out, or the agent is idle.
    fn typed(r: &Arc<Self>, target: &str) {
        let next = {
            let mut typing = r.typing.lock().expect("typing poisoned");
            let Some(t) = typing.get_mut(target) else {
                return;
            };
            let next = t.queue.pop_front();
            if next.is_none() {
                t.busy = false;
            }
            next
        };
        if let Some(cmd) = next {
            let r = Arc::clone(r);
            tokio::spawn(async move { Runner::write(r, cmd).await });
        }
    }

    async fn got(&self, g: Got) {
        // A closed channel means the shell is already exiting; there is nobody
        // left to tell.
        let _ = self.tx.send(Ev::Got(g)).await;
    }

    async fn note(&self, s: String) {
        let _ = self.tx.send(Ev::Note(s)).await;
    }

    async fn one(&self, cmd: Cmd) {
        match &cmd {
            Cmd::Quit => {}

            Cmd::Watch(agent) => self.watch(agent).await,

            // WHERE A CHAT'S OWN CALLS RUN A JOB OR A MONITOR (#1290), read as the operator
            // like every read this pane does: the job's own row, or the agent's monitors. A
            // refusal is the reply.
            Cmd::Runs { chat, on, job, seq } => {
                let (tx, chat, on2, job, seq) =
                    (self.tx.clone(), chat.clone(), on.clone(), *job, *seq);
                let payload = match job {
                    Some(id) => json!({"type": "status", "job_id": id}),
                    None => json!({"type": "monitors"}),
                };
                self.host
                    .operator_then(on, payload, move |out| async move {
                        let _ = tx
                            .send(Ev::Got(Got::Runs {
                                chat,
                                on: on2,
                                job,
                                seq,
                                reply: out.result,
                            }))
                            .await;
                    })
                    .await;
            }

            Cmd::Stream { agent, payload } => {
                let (tx, what) = (self.tx.clone(), cmd.what());
                self.host
                    .operator_then(agent, payload.clone(), move |out| async move {
                        if let Err(err) = Host::read(out) {
                            let _ = tx
                                .send(Ev::Got(Got::Refused {
                                    what,
                                    err,
                                    panel: None,
                                }))
                                .await;
                        }
                    })
                    .await;
            }

            Cmd::OpenTerminal { agent, cols, rows } => {
                let (host, tx, term) = (Arc::clone(&self.host), self.tx.clone(), agent.clone());
                crate::kern::terminal::open(
                    &self.host.clone(),
                    agent,
                    *cols,
                    *rows,
                    done(
                        move |r: Result<crate::kern::terminal::Attach, String>| async move {
                            match r {
                                Ok(a) => {
                                    // The tree first: it is what gives the pane its panel.
                                    if let Some(t) = host.tree() {
                                        let _ = tx.send(Ev::Got(Got::Tree(t))).await;
                                    }
                                    let _ = tx
                                        .send(Ev::Got(Got::TermAttached {
                                            agent: term,
                                            job_id: a.job_id,
                                            replay: a.replay,
                                        }))
                                        .await;
                                }
                                Err(why) => {
                                    let _ = tx.send(Ev::Note(why)).await;
                                }
                            }
                        },
                    ),
                )
                .await;
            }

            // ── reads: no verb, no gate, no cursor ────────────────────────
            Cmd::RootReflect => {
                self.got(Got::RootReflect {
                    id: self.host.root.clone(),
                    runtime: "rust".into(),
                    // `None` here means NO RECORD PROVIDER IS WIRED: the records
                    // stay in RAM, and the statusline says so rather than
                    // implying the tree survives a restart. Wired, it is the one
                    // the root's own `store_id` names (#920, no literal id).
                    provider: if self.host.volatile() {
                        None
                    } else {
                        self.host.store_id()
                    },
                    guid: None,
                })
                .await
            }

            Cmd::Tree => match self.host.tree() {
                Some(t) => self.got(Got::Tree(t)).await,
                None => self.note("the kernel has no root".into()).await,
            },

            Cmd::Agents => {
                self.got(Got::Agents {
                    records: self.host.records(),
                })
                .await
            }

            Cmd::Ps => self.got(Got::Ps(self.host.tasks())).await,

            // the chats' own state (#1260), a field access like the tasks
            Cmd::Asked => {
                let open = fantastic_agents::follow::asked(&self.host.kernel);
                self.got(Got::Asked(open)).await
            }

            Cmd::Rows { agent, full, after } => {
                // `full` re-reads everything and rebuilds the order; otherwise
                // only what came after the shell's newest row, merged in.
                let (tx, who, full) = (self.tx.clone(), agent.clone(), *full);
                self.host
                    .rows(
                        agent,
                        if full { None } else { *after },
                        done(move |(rows, next): fantastic_host::RowsGot| async move {
                            let _ = tx
                                .send(Ev::Got(Got::Rows {
                                    agent: who,
                                    rows,
                                    full,
                                    next,
                                }))
                                .await;
                        }),
                    )
                    .await;
            }

            // READING A SELF-DESCRIPTION IS RENDERING: the shell is the operator,
            // like every other read this pane does. HOW TO CALL it is in the same
            // reflect (`tier`: its verbs' docs), which the pane lists beside the
            // self-description.
            Cmd::Reflect { agent } => {
                let (tx, what, who) = (self.tx.clone(), cmd.what(), agent.clone());
                self.host
                    .operator_then(
                        agent,
                        json!({"type":"reflect","tree":"none","tier":"detailed"}),
                        move |out| async move {
                            let _ = tx
                                .send(Ev::Got(match Host::read(out) {
                                    Ok(reply) => Got::Reflect { agent: who, reply },
                                    Err(err) => Got::Refused {
                                        what,
                                        err,
                                        panel: None,
                                    },
                                }))
                                .await;
                        },
                    )
                    .await;
            }

            // THE KERNEL'S `renderer` verb, as the operator: the agent's ratatui view
            Cmd::Renderer { agent } => {
                let (tx, what, who) = (self.tx.clone(), cmd.what(), agent.clone());
                let root = self.host.root.clone();
                self.host
                    .operator_then(
                        &root,
                        json!({"type": "renderer", "id": agent}),
                        move |out| async move {
                            let _ = tx
                                .send(Ev::Got(match Host::read(out) {
                                    Ok(reply) => Got::Renderer {
                                        agent: who,
                                        ratatui: reply
                                            .get("ratatui")
                                            .and_then(Value::as_str)
                                            .map(str::to_string),
                                    },
                                    Err(err) => Got::Refused {
                                        what,
                                        err,
                                        panel: None,
                                    },
                                }))
                                .await;
                        },
                    )
                    .await;
            }

            // A view's `subscribe`: its call, sent with this shell's row inbox as `$watcher`
            Cmd::Subscribe { agent, call } => {
                let payload = call.payload(Some(&row_watcher(&self.host).0));
                let (tx, who) = (self.tx.clone(), agent.clone());
                self.host
                    .operator_then(agent, payload, move |out| async move {
                        if let Err(e) = Host::read(out) {
                            let _ = tx
                                .send(Ev::Note(format!("{who}: subscribe refused: {e}")))
                                .await;
                        }
                    })
                    .await;
            }

            Cmd::Send {
                target,
                payload,
                panel,
            } => self.act_send(&cmd, target, payload.clone(), *panel).await,
            // typed writes are chained per agent ([`Runner::type_in`]), never run here
            Cmd::Typed { .. } => {}
        }
    }

    /// The synthesized reader for `agent`'s mirror. Named for this terminal (its client),
    /// so a trace shows whose screen was reading.
    fn watcher_of(&self, agent: &str) -> fantastic_kernel::AgentId {
        fantastic_kernel::AgentId::from(
            format!("{}#watch:{agent}", self.host.cfg.client_id).as_str(),
        )
    }

    async fn watch(&self, agent: &fantastic_host::model::AgentId) {
        if self.watches.lock().expect("watches").contains_key(agent) {
            return;
        }
        let k = Arc::clone(&self.host.kernel);
        let w = self.watcher_of(agent);
        let mut rx = k.ensure_inbox(&w);
        let src = fantastic_kernel::AgentId::from(agent.as_str());
        // the shell is the in-process operator
        if let Some(refusal) = fantastic_kernel::send::as_operator(k.watch(&src, w.clone())).await {
            k.remove_inbox(&w);
            self.note(format!("{agent}: watch refused: {refusal}"))
                .await;
            return;
        }
        let tx = self.tx.clone();
        let who = agent.clone();
        let task = tokio::spawn(async move {
            while let Some(item) = rx.recv().await {
                let ev = Ev::Link(crate::ev::LinkEv::AgentEvent {
                    agent: who.clone(),
                    payload: item.into_payload(),
                });
                if tx.send(ev).await.is_err() {
                    break;
                }
            }
        });
        self.watches
            .lock()
            .expect("watches")
            .insert(agent.clone(), task);
    }

    /// One act (#795), ACKED at once; its settle comes later as a message to the shell
    /// ([`settled`]). A refusal at launch is the
    /// answer now. A message (`send`) is the person's: it goes through the channel
    /// ([`by_channel`]); any other verb (the raw verb console, a view's read) is the
    /// shell's, the operator's.
    async fn act_send(
        &self,
        cmd: &Cmd,
        target: &fantastic_host::model::AgentId,
        payload: Value,
        panel: bool,
    ) {
        let (tx, what, to) = (self.tx.clone(), cmd.what(), target.clone());
        let then = move |out| async move {
            settled(tx, what, to, panel, out).await;
        };
        if payload.get("type").and_then(Value::as_str) == Some(SAY) {
            by_channel(&self.host, target, payload, then).await;
        } else {
            self.host.operator_then(target, payload, then).await;
        }
    }
}

/// The verb of the person's message: what goes through the channel from the act path.
const SAY: &str = "send";

/// THE PERSON'S ACT (#1260): `payload` for `target`, handed in to the TUI's channel (the one
/// agent of bundle `tui_channel.tools`), which sends it onward as itself. The hand-in is the
/// shell's call TO the channel; nothing sends as it. `then` runs exactly once: with the
/// onward settle, or at once with the refusal (no channel in the tree, or the channel's
/// lines do not reach the target).
async fn by_channel<F, Fut>(host: &Host, target: &str, payload: Value, then: F)
where
    F: FnOnce(fantastic_kernel::Outcome) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    match fantastic_host::find::one(&host.kernel, fantastic_tui_channel::HANDLER_MODULE) {
        Ok(channel) => {
            host.operator_then(
                &channel,
                fantastic_tui_channel::hand_in(target, payload),
                then,
            )
            .await;
        }
        Err(why) => then(fantastic_kernel::Outcome::refused(json!({ "error": why }))).await,
    }
}

/// AN ACT'S SETTLE, delivered to the shell (#795): the reply to the pane that asked. The act
/// moved the kernel, so the shell then reads the agent's rows on, and `ps` (`App::on_reply`).
async fn settled(
    tx: mpsc::Sender<Ev>,
    what: crate::ev::What,
    target: fantastic_host::model::AgentId,
    panel: bool,
    out: fantastic_kernel::Outcome,
) {
    let failed = out.status != fantastic_kernel::Status::Completed;
    match Host::read(out) {
        Ok(reply) => {
            let _ = tx
                .send(Ev::Got(Got::Sent {
                    target: target.clone(),
                    reply,
                    panel,
                }))
                .await;
            if failed {
                let _ = tx
                    .send(Ev::Note(format!("{target}: the call did not complete")))
                    .await;
            }
        }
        Err(err) => {
            let _ = tx
                .send(Ev::Got(Got::Refused {
                    what,
                    err,
                    panel: panel.then_some(target),
                }))
                .await;
        }
    }
}

/// PUSH, not poll. The kernel's own row tail says exactly when an agent's
/// EXECUTION rows moved: a call moves its target, a settle the settled agent.
///
/// The tail yields rows, and they do NOT arrive in id order, so this never
/// filters by a high-water mark. An AI agent's OWN rows (its messages, folds,
/// views) never pass through here — they land in its memory store, and the AI
/// agent announces them itself (a view's `subscribe`, `spawn_row_watch`).
pub fn spawn_row_tail(host: Arc<Host>, tx: mpsc::Sender<Ev>, after: i64) {
    tokio::spawn(async move {
        let mut tail = host.kernel.tail_rows(after);
        let mut own = OwnReads::default();
        while let Some((_, row)) = tail.recv_row().await {
            let Some(agent) = own.moved(&row) else {
                continue;
            };
            let ev = Ev::Link(crate::ev::LinkEv::RowsMoved { agent });
            if tx.send(ev).await.is_err() {
                return;
            }
        }
    });
}

/// The end of every fork that was an agent's work ([`LinkEv::ForkEnded`]): a chat hands on its
/// answer in one, after its `done` status, and is at rest only when that ended.
///
/// [`LinkEv::ForkEnded`]: crate::ev::LinkEv::ForkEnded
pub fn spawn_fork_ends(host: &Host, tx: mpsc::Sender<Ev>) {
    let mut ends = host.kernel.tasks.fork_ends();
    tokio::spawn(async move {
        while let Some((agent, verb)) = ends.recv().await {
            if crate::presence::INFRA_VERBS.contains(&verb.as_str()) {
                continue;
            }
            let agent = agent.as_str().to_string();
            let ev = Ev::Link(crate::ev::LinkEv::ForkEnded { agent });
            if tx.send(ev).await.is_err() {
                return;
            }
        }
    });
}

/// THIS shell's own reads write rows too (a call row, then its settle, then the root's row
/// that the settle was delivered): they never move anything a view shows, and following
/// them would loop. The calls of its latest reads, by id.
#[derive(Default)]
struct OwnReads(std::collections::VecDeque<i64>);

impl OwnReads {
    /// The agent whose rows `row` moved; none for a row of this shell's own reads.
    fn moved(&mut self, row: &serde_json::Map<String, Value>) -> Option<String> {
        let kind = row.get("kind").and_then(Value::as_str);
        if kind == Some("call")
            && row.get("caller").is_none_or(Value::is_null)
            && row
                .get("verb")
                .and_then(Value::as_str)
                .is_some_and(|v| ["read", "rows", "reflect", "renderer"].contains(&v))
        {
            if let Some(pid) = row.get("id").and_then(Value::as_i64) {
                self.0.push_back(pid);
                if self.0.len() > 512 {
                    self.0.pop_front();
                }
            }
            return None;
        }
        if matches!(kind, Some("settle" | "delivered"))
            && row
                .get("parent")
                .and_then(Value::as_i64)
                .is_some_and(|p| self.0.contains(&p))
        {
            return None;
        }
        let key = if kind == Some("settle") {
            "settled"
        } else {
            "agent"
        };
        row.get(key).and_then(Value::as_str).map(str::to_string)
    }
}

/// The inbox every AI agent's row events land in: one per shell, named for
/// this terminal (its client).
pub fn row_watcher(host: &Host) -> fantastic_kernel::AgentId {
    fantastic_kernel::AgentId::from(format!("{}#rows", host.cfg.client_id).as_str())
}

/// THE ROW EVENT. Every AI agent announces the rows it appends to its memory
/// store — a digest `{id, kind, role, bytes}`, never a body — to the watchers
/// it was given (`watch`, operator-named here). Each one moves that agent's
/// list. Registers the inbox and forwards it; an agent is given it by its view's
/// `subscribe` (`Cmd::Subscribe`).
pub async fn spawn_row_watch(host: Arc<Host>, tx: mpsc::Sender<Ev>) {
    let w = row_watcher(&host);
    let mut rx = host.kernel.ensure_inbox(&w);
    tokio::spawn(async move {
        while let Some(item) = rx.recv().await {
            let Some(agent) = item
                .payload
                .get("source")
                .and_then(Value::as_str)
                .map(str::to_string)
            else {
                continue;
            };
            // the agent's own `row` event, as an event of that agent: its view's `on` maps it
            let ev = Ev::Link(crate::ev::LinkEv::AgentEvent {
                agent,
                payload: (*item.payload).clone(),
            });
            if tx.send(ev).await.is_err() {
                return;
            }
        }
    });
}

/// NEVER DROP (#860 8.2; the owner in #851: "BACKPRESSURE, never drop … This replaces
/// drop-oldest everywhere"). For a SYNCHRONOUS sender that may neither wait for room
/// nor drop: an item goes straight into the channel while it has room and nothing is
/// spilled; else it SPILLS into an unbounded queue (the overflow the owner allows
/// where a sender must never block), which ONE task feeds into the channel, in order,
/// waiting for room. The wait is that task's, never the sender's.
pub(crate) struct Spill<T> {
    tx: mpsc::Sender<T>,
    q: Arc<std::sync::Mutex<std::collections::VecDeque<T>>>,
    wake: Arc<tokio::sync::Notify>,
}

impl<T: Send + 'static> Spill<T> {
    /// A spill into `tx`, its feeder started (on the current runtime).
    pub(crate) fn new(tx: mpsc::Sender<T>) -> Self {
        let s = Self {
            tx,
            q: Arc::default(),
            wake: Arc::default(),
        };
        let (tx, q, wake) = (s.tx.clone(), Arc::clone(&s.q), Arc::clone(&s.wake));
        tokio::spawn(async move {
            loop {
                wake.notified().await;
                loop {
                    // ROOM FIRST, then the oldest spilled item, sent under the queue's lock:
                    // a push that finds the queue empty never overtakes one in flight
                    let Ok(room) = tx.reserve().await else { return };
                    let mut q = q.lock().expect("spill");
                    let Some(item) = q.pop_front() else { break };
                    room.send(item);
                }
            }
        });
        s
    }

    /// Hand `item` on, never waiting and never dropping it. Only a channel whose
    /// reader is gone takes nothing (there is no one left to tell).
    pub(crate) fn push(&self, item: T) {
        if self.tx.is_closed() {
            return;
        }
        let mut q = self.q.lock().expect("spill");
        if q.is_empty() {
            match self.tx.try_send(item) {
                Ok(()) | Err(mpsc::error::TrySendError::Closed(_)) => return,
                Err(mpsc::error::TrySendError::Full(item)) => q.push_back(item),
            }
        } else {
            q.push_back(item);
        }
        self.wake.notify_one();
    }
}

/// The kernel's state feed. The callback is SYNCHRONOUS and runs inline on the
/// dispatching task under a read lock, so it does the least possible work: one
/// [`Spill::push`] into this shell's own channel, which never waits and never drops.
pub fn subscribe_state(host: &Arc<Host>, tx: mpsc::Sender<Ev>) {
    let tx = Spill::new(tx);
    // The second argument is a traffic event's raw body. The shell shows no bytes,
    // so it is ignored here.
    let sub: fantastic_kernel::StateSubscriber =
        Arc::new(move |v: &Value, _body: Option<&fantastic_kernel::Blob>| {
            // a list the left pane draws said what it lists changed (`kern/kernels`), or a chat
            // that a question to the person opened or closed (#1260): its event, as an agent's,
            // so the shell reads it again
            if v.get("kind").and_then(Value::as_str) == Some("emit")
                && matches!(
                    v.pointer("/payload/type").and_then(Value::as_str),
                    Some(
                        fantastic_kernels::follow::TREE_CHANGED
                            | fantastic_ai::asked::OPENED
                            | fantastic_ai::asked::CLOSED
                    )
                )
            {
                if let (Some(agent), Some(payload)) =
                    (v.get("agent_id").and_then(Value::as_str), v.get("payload"))
                {
                    tx.push(Ev::Link(crate::ev::LinkEv::AgentEvent {
                        agent: agent.to_string(),
                        payload: payload.clone(),
                    }));
                }
                return;
            }
            if let Ok(ev) = serde_json::from_value::<fantastic_host::model::StateEvent>(v.clone()) {
                tx.push(Ev::Link(crate::ev::LinkEv::State(ev)));
            }
        });
    host.kernel.add_state_subscriber(sub);
}

#[cfg(test)]
mod own_reads_tests {
    use super::*;

    fn moved(own: &mut OwnReads, row: Value) -> Option<String> {
        own.moved(row.as_object().expect("a row"))
    }

    /// The shell shows the root: its read of the root's rows ends in a `delivered` row on
    /// the root. Followed, that row was the next read's cause, without end.
    #[test]
    fn no_row_of_the_shells_own_read_moves_an_agent() {
        let mut own = OwnReads::default();
        for row in [
            json!({"kind": "call", "id": 7, "agent": "mem", "verb": "read", "caller": null}),
            json!({"kind": "settle", "id": 8, "agent": "core", "parent": 7, "settled": "mem"}),
            json!({"kind": "delivered", "id": 9, "agent": "core", "parent": 7, "settle": 8}),
        ] {
            assert_eq!(moved(&mut own, row.clone()), None, "{row}");
        }
    }

    #[test]
    fn every_row_of_an_agents_call_moves_its_agent() {
        let mut own = OwnReads::default();
        for (row, agent) in [
            (
                json!({"kind": "call", "id": 7, "agent": "mem", "verb": "read", "caller": "talk"}),
                "mem",
            ),
            (
                json!({"kind": "settle", "id": 8, "agent": "core", "parent": 7, "settled": "mem"}),
                "mem",
            ),
            (
                json!({"kind": "delivered", "id": 9, "agent": "core", "parent": 7, "settle": 8}),
                "core",
            ),
        ] {
            assert_eq!(
                moved(&mut own, row.clone()).as_deref(),
                Some(agent),
                "{row}"
            );
        }
    }
}

#[cfg(test)]
mod spill_tests {
    use super::Spill;
    use tokio::sync::mpsc;

    #[tokio::test]
    async fn a_full_channel_spills_and_every_item_arrives_in_order() {
        let (tx, mut rx) = mpsc::channel(1);
        let spill = Spill::new(tx);
        // nobody reads while these go: one fits, the rest spill; none waits, none drops
        for i in 0..100u32 {
            spill.push(i);
        }
        let mut got = Vec::new();
        while got.len() < 100 {
            got.push(rx.recv().await.expect("an item"));
        }
        assert_eq!(got, (0..100).collect::<Vec<_>>());
        // drained: the next item goes straight in, behind nothing
        spill.push(100);
        assert_eq!(rx.recv().await, Some(100));
    }

    #[tokio::test]
    async fn a_gone_reader_takes_nothing_and_holds_nothing() {
        let (tx, rx) = mpsc::channel(1);
        let spill = Spill::new(tx);
        drop(rx);
        for i in 0..10u32 {
            spill.push(i);
        }
        assert!(spill.q.lock().expect("spill").is_empty());
    }
}

/// THE TUI'S CHANNEL (#1260), through the act path: a message the shell sends reaches the chat
/// from the channel agent, and an answer with `re` closes the chat's open question.
#[cfg(test)]
pub(crate) mod channel_tests {
    use super::*;
    use fantastic_kernel::{Agent, AgentId, Item, Kernel};

    const CHAT: &str = "ai";
    const CHANNEL: &str = "tui";

    /// A host on a kernel: the root, the memory store, a chat on it (no provider), and the
    /// channel holding its `send` line on the root's tree, as the blueprint's does.
    pub(crate) async fn world(name: &str) -> (Arc<Host>, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("fc-channel-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut kernel = Kernel::with_storage(fantastic_kernel::StorageMode::Disk {
            state_dir: dir.join(".fantastic"),
            work_dir: dir.clone(),
        });
        kernel.bundles.register(
            fantastic_ram_store::HANDLER_MODULE,
            fantastic_ram_store::RamStoreBundle::default(),
        );
        kernel.bundles.register(
            fantastic_ai_core::chat_bundle::HANDLER_MODULE,
            fantastic_ai_core::chat_bundle::AiChatBundle,
        );
        kernel.bundles.register(
            fantastic_tui_channel::HANDLER_MODULE,
            fantastic_tui_channel::TuiChannelBundle,
        );
        let kernel = Arc::new(kernel);
        // the guid a booted root mints: the store keys every row by it
        let root = Agent::new(
            AgentId::from("kernel"),
            None,
            None,
            serde_json::Map::from_iter([("guid".to_string(), json!("test-guid"))]),
            dir.join(".fantastic"),
            false,
        );
        fantastic_kernel::test_support::register(&kernel, Arc::clone(&root));
        kernel.set_root(root);
        let host = Arc::new(Host {
            kernel,
            cfg: fantastic_host::ClientCfg::here(),
            root: "kernel".to_string(),
        });
        for spec in [
            json!({"id": "memory", "handler_module": fantastic_ram_store::HANDLER_MODULE}),
            json!({"id": CHAT, "handler_module": fantastic_ai_core::chat_bundle::HANDLER_MODULE,
                   "memory_store_id": "memory", "can": {"memory": {"call": ["*"]}}}),
            json!({"id": CHANNEL, "handler_module": fantastic_tui_channel::HANDLER_MODULE,
                   "can": {"kernel": {"call": [SAY]}}}),
        ] {
            let mut payload = spec.as_object().unwrap().clone();
            payload.insert("type".into(), json!("create_agent"));
            payload.insert("parent_id".into(), json!("kernel"));
            let out = fantastic_host::cps::op(&host, "kernel", Value::Object(payload)).await;
            assert!(out.result.get("error").is_none(), "{:?}", out.result);
        }
        // the chat's boot reads its history first: a question asked before it ends is cleared
        assert!(
            fantastic_ai::state::until_quiet(
                &host.kernel,
                &AgentId::from(CHAT),
                std::time::Duration::from_secs(10)
            )
            .await,
            "the chat booted"
        );
        (host, dir)
    }

    /// The chat asks the person: its own `inquiry`. The question's `re`.
    async fn ask(host: &Host) -> i64 {
        let r = fantastic_kernel::test_support::as_agent(
            CHAT,
            fantastic_kernel::test_support::settled(
                &host.kernel,
                vec![Item::new(
                    AgentId::from(CHAT),
                    json!({"type": "inquiry", "text": "which colour?", "reply_client_id": "tui-t"}),
                )],
            ),
        )
        .await
        .remove(0)
        .result;
        assert_eq!(r["accepted"], json!(true), "{r}");
        r["re"].as_i64().expect("the question's re")
    }

    /// The shell sends `payload` to the chat on the act path; the reply its settle brings.
    async fn act(host: &Arc<Host>, payload: Value) -> Value {
        let (tx, mut rx) = mpsc::channel(64);
        let cmds = spawn(Arc::clone(host), tx);
        cmds.send(Cmd::Send {
            target: CHAT.into(),
            payload,
            panel: false,
        })
        .await
        .unwrap();
        let got = async {
            loop {
                match rx.recv().await.expect("the shell's channel stays open") {
                    Ev::Got(Got::Sent { reply, .. }) => return reply,
                    Ev::Got(Got::Refused { err, .. }) => panic!("refused: {err:?}"),
                    _ => {}
                }
            }
        };
        let reply = tokio::time::timeout(std::time::Duration::from_secs(10), got)
            .await
            .expect("the act settled (hang guard)");
        let _ = cmds.send(Cmd::Quit).await;
        reply
    }

    /// The `[from …]` line of each row of the chat's that carries one: its store's rows, read
    /// as the chat (they are keyed by their owner).
    async fn heads(host: &Host) -> Vec<fantastic_ai::route::header::Vouched> {
        let r = fantastic_kernel::test_support::as_agent(
            CHAT,
            fantastic_kernel::test_support::settled(
                &host.kernel,
                vec![Item::new(AgentId::from("memory"), json!({"type": "read"}))],
            ),
        )
        .await
        .remove(0)
        .result;
        r["rows"]
            .as_array()
            .unwrap_or_else(|| panic!("rows: {r}"))
            .iter()
            .filter_map(|row| {
                fantastic_ai::route::header::vouched(
                    fantastic_ai::grammar::Grammar::shipped(),
                    fantastic_ai::folds::row_content(row),
                )
            })
            .collect()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_tui_message_reaches_the_chat_from_the_channel() {
        let (host, dir) = world("say").await;
        let reply = act(
            &host,
            json!({"type": SAY, "text": "hello", "client_id": "tui-t", "to": [CHAT]}),
        )
        .await;
        assert_eq!(reply["accepted"], json!(true), "{reply}");
        let heads = heads(&host).await;
        assert_eq!(heads.len(), 1, "one message, under its sender's line");
        assert_eq!(heads[0].from, CHANNEL);
        assert_eq!(heads[0].re, None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #1328: an act brings its reply alone; the rows it moved are read on from where the last
    /// read ended (`App::due`), never from the first one by each act.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_act_reads_no_history_of_its_target() {
        let (host, dir) = world("history").await;
        let (tx, mut rx) = mpsc::channel(64);
        let cmds = spawn(Arc::clone(&host), tx);
        cmds.send(Cmd::Send {
            target: CHAT.into(),
            payload: json!({"type": "reflect"}),
            panel: true,
        })
        .await
        .unwrap();
        cmds.send(Cmd::Quit).await.unwrap();
        // the channel ends once the act's last word was sent
        let mut got = Vec::new();
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while let Some(ev) = rx.recv().await {
                got.push(ev);
            }
        })
        .await
        .expect("the act ended (hang guard)");
        assert!(got.iter().any(|e| matches!(e, Ev::Got(Got::Sent { .. }))));
        assert!(
            !got.iter().any(|e| matches!(e, Ev::Got(Got::Rows { .. }))),
            "the act read its target's rows from the start"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_tui_answer_with_re_closes_the_chats_open_question() {
        let (host, dir) = world("answer").await;
        let re = ask(&host).await;
        let chat = AgentId::from(CHAT);
        assert_eq!(fantastic_ai::asked::held(&host.kernel, &chat).len(), 1);
        let reply = act(
            &host,
            json!({"type": SAY, "text": "blue", "client_id": "tui-t", "to": [CHAT], "re": re}),
        )
        .await;
        assert_eq!(reply["accepted"], json!(true), "{reply}");
        assert_eq!(
            fantastic_ai::asked::held(&host.kernel, &chat),
            Vec::<Value>::new(),
            "the answer closed the question"
        );
        let heads = heads(&host).await;
        assert!(
            heads.iter().any(|h| h.from == CHANNEL && h.re == Some(re)),
            "the answer's line names the channel and the question"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #1260: a chat nobody opened asks, and the shell is told; what it reads then holds the
    /// question, and after the answer (another client's too) it holds none.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_shell_is_told_when_a_chats_question_opens_and_closes() {
        use crate::ev::LinkEv;
        let (host, dir) = world("asks").await;
        let (tx, mut rx) = mpsc::channel(64);
        subscribe_state(&host, tx);
        let mut told = async |kind: &str| {
            let next = async {
                loop {
                    match rx.recv().await.expect("the shell's channel stays open") {
                        Ev::Link(LinkEv::AgentEvent { agent, payload })
                            if payload["type"] == kind =>
                        {
                            return (agent, payload["re"].as_i64());
                        }
                        _ => {}
                    }
                }
            };
            tokio::time::timeout(std::time::Duration::from_secs(10), next)
                .await
                .unwrap_or_else(|_| panic!("no {kind} (hang guard)"))
        };
        let open = async || match answers(&host, vec![Cmd::Asked]).await.as_slice() {
            [Ev::Got(Got::Asked(q))] => q.clone(),
            other => panic!("{other:?}"),
        };
        let re = ask(&host).await;
        assert_eq!(
            told(fantastic_ai::asked::OPENED).await,
            (CHAT.to_string(), Some(re))
        );
        let q = open().await;
        assert_eq!(q.len(), 1);
        assert_eq!((&q[0]["re"], &q[0]["asker"]), (&json!(re), &json!(CHAT)));
        assert_eq!(q[0]["text"], "which colour?");
        act(
            &host,
            json!({"type": SAY, "text": "blue", "client_id": "a-page", "to": [CHAT], "re": re}),
        )
        .await;
        assert_eq!(
            told(fantastic_ai::asked::CLOSED).await,
            (CHAT.to_string(), Some(re))
        );
        assert!(open().await.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What the shell is told of `cmds`, all of it: the channel ends once the last one's
    /// answer was sent.
    async fn answers(host: &Arc<Host>, cmds: Vec<Cmd>) -> Vec<Ev> {
        let (tx, mut rx) = mpsc::channel(64);
        let c = spawn(Arc::clone(host), tx);
        let said = format!("{cmds:?}");
        for cmd in cmds {
            c.send(cmd).await.unwrap();
        }
        c.send(Cmd::Quit).await.unwrap();
        let mut got = Vec::new();
        let all = async {
            while let Some(ev) = rx.recv().await {
                got.push(ev);
            }
        };
        if tokio::time::timeout(std::time::Duration::from_secs(10), all)
            .await
            .is_err()
        {
            panic!("{said} did not end (hang guard); so far: {got:?}");
        }
        got
    }

    /// A command to an agent that is not there comes back once, filed under what asked and
    /// for the pane that asked, never lost.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_refused_command_is_told_to_the_pane_that_asked() {
        use crate::ev::What;
        let (host, dir) = world("refusals").await;
        let gone = || "nobody".to_string();
        for (cmd, want, pane) in [
            (Cmd::Reflect { agent: gone() }, What::Reflect, None),
            (
                Cmd::Stream {
                    agent: gone(),
                    payload: json!({"type": "ack"}),
                },
                What::Send,
                None,
            ),
            (
                Cmd::Send {
                    target: gone(),
                    payload: json!({"type": "reflect"}),
                    panel: true,
                },
                What::Send,
                Some(gone()),
            ),
        ] {
            let said = format!("{cmd:?}");
            let got = answers(&host, vec![cmd]).await;
            let [Ev::Got(Got::Refused { what, err, panel })] = got.as_slice() else {
                panic!("{said}: {got:?}");
            };
            assert_eq!((what, panel), (&want, &pane), "{said}");
            assert!(err.to_string().contains("nobody"), "{said}: {err}");
        }
        // the operator is refused no agent's view: one that is not there has none, said once
        let got = answers(&host, vec![Cmd::Renderer { agent: gone() }]).await;
        assert!(
            matches!(got.as_slice(), [Ev::Got(Got::Renderer { agent, ratatui: None })] if agent == "nobody"),
            "{got:?}"
        );
        // the ones that belong to no pane are notes. (A watch is not among them: the kernel
        // refuses the operator none, and an agent that is not there has nothing to mirror.)
        let call = serde_json::from_value(json!({"verb": "watch"})).unwrap();
        for (cmd, says) in [
            (
                Cmd::Subscribe {
                    agent: gone(),
                    call,
                },
                "nobody: subscribe refused: ",
            ),
            (
                Cmd::OpenTerminal {
                    agent: gone(),
                    cols: 80,
                    rows: 24,
                },
                "no terminal `nobody` in the tree",
            ),
        ] {
            let got = answers(&host, vec![cmd]).await;
            let [Ev::Note(n)] = got.as_slice() else {
                panic!("{says}: {got:?}");
            };
            assert!(n.starts_with(says), "{n}");
        }
        // where a chat's job ran, gone: the refusal is the reply, so its line can go
        let read = Cmd::Runs {
            chat: CHAT.into(),
            on: gone(),
            job: Some(7),
            seq: 2,
        };
        let got = answers(&host, vec![read]).await;
        let [Ev::Got(Got::Runs {
            job, seq, reply, ..
        })] = got.as_slice()
        else {
            panic!("{got:?}");
        };
        assert_eq!((job, seq), (&Some(7), &2));
        assert!(reply["error"].is_string(), "{reply}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// With no channel agent the person's acts are refused and nobody gets them; a refused
    /// key does not hold back the ones typed after it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn with_no_channel_the_persons_acts_are_refused_one_by_one() {
        let (h, dir) = crate::kern::scripted::host("no-channel", json!({}), &[], vec![]);
        let host = Arc::new(h);
        let key = |c: &str| Cmd::Typed {
            target: "kernel".into(),
            job_id: 1,
            data: c.into(),
        };
        let say = Cmd::Send {
            target: "kernel".into(),
            payload: json!({"type": SAY, "text": "hi"}),
            panel: false,
        };
        let got = answers(&host, vec![say, key("a"), key("b"), key("c")]).await;
        assert_eq!(got.len(), 4, "{got:?}");
        for ev in &got {
            let Ev::Got(Got::Refused { err, .. }) = ev else {
                panic!("{ev:?}");
            };
            assert!(err.to_string().contains("tui_channel.tools"), "{err}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_kernel_with_no_root_has_no_tree_and_says_so() {
        let host = Arc::new(Host {
            kernel: Arc::new(Kernel::new()),
            cfg: fantastic_host::ClientCfg::here(),
            root: "kernel".into(),
        });
        let got = answers(&host, vec![Cmd::Tree]).await;
        assert!(
            matches!(got.as_slice(), [Ev::Note(n)] if n == "the kernel has no root"),
            "{got:?}"
        );
    }

    /// An act that ended without completing and without a refusal: its reply is shown, and
    /// the note says it did not complete.
    #[tokio::test]
    async fn an_act_that_did_not_complete_is_said_beside_its_reply() {
        use fantastic_kernel::{Outcome, Status};
        let (tx, mut rx) = mpsc::channel(8);
        let what = crate::ev::What::Send;
        let half = Outcome::new(None, Status::Errored, json!({"written": 1}));
        settled(tx.clone(), what, "ai".into(), true, half).await;
        let whole = Outcome::new(None, Status::Completed, json!({"written": 2}));
        settled(tx, what, "ai".into(), true, whole).await;
        let mut got = Vec::new();
        while let Some(ev) = rx.recv().await {
            got.push(match ev {
                Ev::Got(Got::Sent { reply, panel, .. }) => format!("{reply} {panel}"),
                Ev::Note(n) => n,
                other => panic!("{other:?}"),
            });
        }
        assert_eq!(
            got,
            [
                "{\"written\":1} true",
                "ai: the call did not complete",
                "{\"written\":2} true"
            ]
        );
    }
}
