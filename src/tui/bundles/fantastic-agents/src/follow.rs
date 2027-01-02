//! THE SIDEBAR FOLLOWS THE KERNEL, as the agent: from its `boot` on it taps the kernel's
//! state stream (inside the kernel, as the agent — never through a view) and publishes what
//! its tree shows changed on ITS OWN inbox. Its view watches only it: one publisher, many
//! view-models.
//!
//! What it publishes (each `{type, …}` on the agent list's id):
//! - `tree_changed {}` — an agent was created, deleted or updated (`update_agent`) (a
//!   kernel that connected or left is the `kernels` agent's, `kern/kernels`);
//! - `status_changed {agent, phase}` — a chat's call moved (its own `status` event). The
//!   agent list keeps each chat's LAST phase — a call's end (`done`, `failed`,
//!   `awaiting`) and `paused` stay until the next call moves the chat; `idle` drops it.
//!   An exec agent's job that started (`running`) or ended (`done`) is told the same way and
//!   not kept: the view reads the agent's jobs then, and needs no watch on it, which would
//!   bring all that its jobs print (#1522);
//! - `line_summary_changed {agent, text, ts}` — a chat wrote a new one-line summary of what
//!   it does now (its own `line_summary_changed {text, ts}`, #709). The agent list keeps each
//!   chat's latest line;
//! - `inquiries_changed {agent, open}` — a question a chat asked the person opened or
//!   closed (its own `inquiry_opened` / `inquiry_closed`, #1260); `open` is how many that
//!   chat holds open now;
//! - `files_changed {path, change}` — an entry of a folder the files agent watches was
//!   `added` or `removed`. A file written in place (`modified`) is no change of the tree:
//!   the process's own log in the files root is written on every call.
//!
//! The tap reads only events the kernel publishes: a copy of a call made to an agent is a
//! `send`, never an `emit`, so none of the agent list's (or its view's) own reads come back.
//!
//! WHAT A CHAT SAID BEFORE THE TAP (#709): after a restart the kernel boots agents in its
//! roster order, so a chat that boots before the agent list may restore its line, or say
//! `paused`, before the tap listens. When it starts following, the agent list reads what
//! each AI chat already holds ([`fantastic_ai::line_summary::held`],
//! [`fantastic_ai::pause::held`]) and keeps it ([`seed`]); what the tap hears after that
//! is newer. Nothing is published for it: a view reads the agent list's `reflect` on open.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

use fantastic_kernel::{AgentId, Kernel, SubscriberToken};
use serde_json::{json, Map, Value};

/// The event types the agent list publishes on its own inbox.
pub const TREE_CHANGED: &str = "tree_changed";
pub const STATUS_CHANGED: &str = "status_changed";
pub const LINE_SUMMARY_CHANGED: &str = fantastic_ai::line_summary::EVENT;
pub const INQUIRIES_CHANGED: &str = "inquiries_changed";
pub const FILES_CHANGED: &str = "files_changed";

/// The agent an agent list reads, as its record names it: the files agent whose folder the
/// tree shows (`files_id`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Named {
    pub files: Option<String>,
}

/// What agent list `me`'s record names.
#[must_use]
pub fn named(kernel: &Kernel, me: &AgentId) -> Named {
    let meta = kernel
        .resolve_target(me.as_str())
        .map(|a| a.record().meta)
        .unwrap_or_default();
    let s = |k: &str| {
        meta.get(k)
            .and_then(Value::as_str)
            .filter(|v| !v.is_empty())
            .map(str::to_string)
    };
    Named {
        files: s("files_id"),
    }
}

/// What one published kernel event is to the tree, or nothing.
#[derive(Debug, PartialEq)]
pub enum Change {
    Tree,
    Status {
        agent: String,
        phase: String,
        /// Whether the chat says that a reply to one of its calls is still to come.
        waits: Option<bool>,
    },
    Job {
        agent: String,
        phase: &'static str,
    },
    Line {
        agent: String,
        text: String,
        ts: f64,
    },
    Inquiries {
        agent: String,
        open: u64,
    },
    File {
        path: String,
        change: &'static str,
    },
}

/// The phase of a chat whose model stopped while a reply to one of its calls is still out.
const WAITING: &str = "waiting";

/// The event of another agent that changes the tree: a record edited through `update_agent`.
const TREE_EMITS: [&str; 1] = ["agent_updated"];

/// One state-stream event → the change it is to the tree. An `emit` mirrored to a watcher is
/// published again under the WATCHER's id: each rule names whose event it takes (a chat's own
/// status is its `source`, so is a chat's question, a folder change is the files
/// agent's, a job is told only of an exec agent, [`start`]), so a mirror is never taken for a
/// second change.
#[must_use]
pub fn change_of(ev: &Value, ids: &Named) -> Option<Change> {
    let s = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
    let at = s(ev, "agent_id")?;
    match ev.get("kind").and_then(Value::as_str)? {
        "added" | "removed" => Some(Change::Tree),
        "emit" => {
            let p = ev.get("payload")?;
            let ty = s(p, "type")?;
            match ty.as_str() {
                t if TREE_EMITS.contains(&t) => Some(Change::Tree),
                "status" => {
                    let phase = s(p, "phase").filter(|x| !x.is_empty())?;
                    let waits = p.pointer("/detail/waits").and_then(Value::as_bool);
                    (s(p, "source").as_deref() == Some(at.as_str())).then_some(Change::Status {
                        agent: at,
                        phase,
                        waits,
                    })
                }
                "job_started" => Some(Change::Job {
                    agent: at,
                    phase: "running",
                }),
                "job_done" => Some(Change::Job {
                    agent: at,
                    phase: "done",
                }),
                t if t == LINE_SUMMARY_CHANGED => {
                    let text = s(p, "text")?;
                    let ts = p.get("ts").and_then(Value::as_f64)?;
                    (s(p, "source").as_deref() == Some(at.as_str())).then_some(Change::Line {
                        agent: at,
                        text,
                        ts,
                    })
                }
                fantastic_ai::asked::OPENED | fantastic_ai::asked::CLOSED => {
                    let open = p.get("open").and_then(Value::as_u64)?;
                    (s(p, "source").as_deref() == Some(at.as_str()))
                        .then_some(Change::Inquiries { agent: at, open })
                }
                "changed" if ids.files.as_deref() == Some(at.as_str()) => {
                    let path = s(p, "path")?;
                    let change = match s(p, "kind")?.as_str() {
                        "added" => "added",
                        "deleted" => "removed",
                        _ => return None,
                    };
                    Some(Change::File { path, change })
                }
                _ => None,
            }
        }
        _ => None,
    }
}

/// Each agent list's tap on this kernel, the last phase of each chat it has seen moving
/// (a chat that never moved, or went `idle`, has none), and each chat's latest line.
#[derive(Default)]
pub struct Follow {
    taps: Mutex<HashMap<String, SubscriberToken>>,
    phases: Mutex<HashMap<String, BTreeMap<String, String>>>,
    lines: Mutex<HashMap<String, BTreeMap<String, Value>>>,
}

fn follow(kernel: &Kernel) -> Arc<Follow> {
    kernel.extension::<Follow>("agents.follow")
}

/// The phases agent list `me` holds now: `{chat: phase}`, each chat's last phase.
#[must_use]
pub fn phases(kernel: &Kernel, me: &AgentId) -> Value {
    let f = follow(kernel);
    let all = f.phases.lock().expect("phases poisoned");
    json!(all.get(me.as_str()).cloned().unwrap_or_default())
}

/// The lines agent list `me` holds now: `{chat: {text, ts}}`, each chat's latest.
#[must_use]
pub fn lines(kernel: &Kernel, me: &AgentId) -> Value {
    let f = follow(kernel);
    let all = f.lines.lock().expect("lines poisoned");
    json!(all.get(me.as_str()).cloned().unwrap_or_default())
}

/// The bundle of an AI chat, or the base of its bundle: the agents whose line, pause, questions and colour the list reads.
const AI_CHAT: &str = "ai_chat.tools";

/// The bundle of an exec agent, or the base of its bundle: the agents whose jobs the list tells.
const EXEC: &str = "exec_bridge.tools";

/// Whether agent `id` of `kernel` is of `bundle`, or of one made over it.
fn is_of(kernel: &Kernel, id: &AgentId, bundle: &str) -> bool {
    kernel
        .resolve_target(id.as_str())
        .and_then(|a| a.handler_module.clone())
        .is_some_and(|m| kernel.bundles.base_of(&m) == bundle)
}

/// What an AI chat holds when the agent list starts following it: its current line
/// `(text, ts)` and whether it is paused.
#[derive(Debug, Clone, PartialEq)]
pub struct Held {
    pub agent: String,
    pub line: Option<(String, f64)>,
    pub paused: bool,
}

/// The AI chats of `kernel`, in roster order.
fn chats(kernel: &Kernel) -> Vec<AgentId> {
    kernel
        .agent_ids()
        .into_iter()
        .filter(|id| is_of(kernel, id, AI_CHAT))
        .collect()
}

/// What each AI chat of `kernel` holds now, in roster order.
fn held_now(kernel: &Kernel) -> Vec<Held> {
    chats(kernel)
        .into_iter()
        .map(|id| Held {
            agent: id.as_str().to_string(),
            line: fantastic_ai::line_summary::held(kernel, &id),
            paused: fantastic_ai::pause::held(kernel, &id),
        })
        .collect()
}

/// A chat's line kept, unless the list already keeps a newer one: `true` when it is
/// kept. A line the tap queued before the list read the chat's state can arrive after
/// that read; it is older and is not kept.
fn keep_line(mine: &mut BTreeMap<String, Value>, agent: &str, text: &str, ts: f64) -> bool {
    let newer = mine
        .get(agent)
        .and_then(|l| l.get("ts"))
        .and_then(Value::as_f64)
        .is_some_and(|kept| kept > ts);
    if !newer {
        mine.insert(agent.to_string(), json!({"text": text, "ts": ts}));
    }
    !newer
}

/// What the chats held when the list started, kept: each line unless a newer one is kept,
/// and `paused` for a paused chat the tap has not yet heard move.
fn seed(
    lines: &mut BTreeMap<String, Value>,
    phases: &mut BTreeMap<String, String>,
    held: Vec<Held>,
) {
    for h in held {
        if let Some((text, ts)) = &h.line {
            keep_line(lines, &h.agent, text, *ts);
        }
        if h.paused {
            phases
                .entry(h.agent)
                .or_insert_with(|| "paused".to_string());
        }
    }
}

/// THE PHASE THE LIST SHOWS for a chat's `status` (`None`: as it was): `was` is the one it holds,
/// `waits` what the chat says with it, `out` whether a reply to one of its calls is still out now.
/// A chat is not done before its replies came: a pass that ended with calls out is [`WAITING`],
/// and is `done` once the chat says that it waits for nothing.
fn shown_phase(
    was: Option<&String>,
    phase: String,
    waits: Option<bool>,
    out: bool,
) -> Option<String> {
    let held = was.is_some_and(|w| w == WAITING);
    match (phase.as_str(), waits) {
        ("done", Some(true)) => Some(WAITING.to_string()),
        ("idle", Some(false)) => held.then(|| "done".to_string()),
        ("idle", _) if out => Some(WAITING.to_string()),
        _ => Some(phase),
    }
}

/// A chat's `status` kept: its phase is its last until the next one; `idle` (a resume with
/// nothing held) leaves it with none.
fn keep_phase(mine: &mut BTreeMap<String, String>, agent: &str, phase: &str) {
    if phase == "idle" {
        mine.remove(agent);
    } else {
        mine.insert(agent.to_string(), phase.to_string());
    }
}

/// The questions the AI chats of `kernel` asked the person and hold open, oldest first:
/// what each chat read from its own history (#1260, [`fantastic_ai::asked::held`]).
#[must_use]
pub fn asked(kernel: &Kernel) -> Vec<Value> {
    let mut all: Vec<Value> = chats(kernel)
        .iter()
        .flat_map(|id| fantastic_ai::asked::held(kernel, id))
        .collect();
    all.sort_by(|a, b| {
        let ts = |q: &Value| q.get("ts").and_then(Value::as_f64).unwrap_or(0.0);
        ts(a).total_cmp(&ts(b))
    });
    all
}

/// The colour of each AI chat's robot whose record names one (`ui.robot`), by chat.
#[must_use]
pub fn robots(kernel: &Kernel) -> Map<String, Value> {
    let named = |id: &AgentId| {
        let meta = kernel.resolve_target(id.as_str())?.record().meta;
        let robot = meta.get("ui")?.get("robot")?.as_str()?.to_string();
        Some((id.as_str().to_string(), Value::String(robot)))
    };
    chats(kernel).iter().filter_map(named).collect()
}

/// How many questions the AI chats hold open now.
#[must_use]
pub fn open_questions(kernel: &Kernel) -> usize {
    chats(kernel)
        .iter()
        .map(|id| fantastic_ai::asked::held(kernel, id).len())
        .sum()
}

/// Start following the kernel for agent list `me`; a second call is a no-op.
pub fn start(kernel: &Arc<Kernel>, me: &AgentId) {
    let f = follow(kernel);
    let mut taps = f.taps.lock().expect("taps poisoned");
    if taps.contains_key(me.as_str()) {
        return;
    }
    let me_key = me.as_str().to_string();
    let me = me.clone();
    let ids = named(kernel, &me);
    let token = kernel.publish_changes(
        me.clone(),
        move |ev: &Value| change_of(ev, &ids),
        move |k, c| {
            Some(match c {
                Change::Tree => json!({"type": TREE_CHANGED}),
                Change::Status {
                    agent,
                    phase,
                    waits,
                } => {
                    let out = fantastic_ai::waits(k, &AgentId::from(agent.as_str()));
                    let f = follow(k);
                    let mut all = f.phases.lock().expect("phases poisoned");
                    let mine = all.entry(me.as_str().to_string()).or_default();
                    let phase = shown_phase(mine.get(&agent), phase, waits, out)?;
                    keep_phase(mine, &agent, &phase);
                    drop(all);
                    json!({"type": STATUS_CHANGED, "agent": agent, "phase": phase})
                }
                Change::Job { agent, phase } => {
                    if !is_of(k, &AgentId::from(agent.as_str()), EXEC) {
                        return None;
                    }
                    json!({"type": STATUS_CHANGED, "agent": agent, "phase": phase})
                }
                Change::Line { agent, text, ts } => {
                    let f = follow(k);
                    let kept = keep_line(
                        f.lines
                            .lock()
                            .expect("lines poisoned")
                            .entry(me.as_str().to_string())
                            .or_default(),
                        &agent,
                        &text,
                        ts,
                    );
                    if !kept {
                        return None;
                    }
                    json!({"type": LINE_SUMMARY_CHANGED, "agent": agent, "text": text, "ts": ts})
                }
                Change::Inquiries { agent, open } => {
                    json!({"type": INQUIRIES_CHANGED, "agent": agent, "open": open})
                }
                Change::File { path, change } => {
                    json!({"type": FILES_CHANGED, "path": path, "change": change})
                }
            })
        },
    );
    taps.insert(me_key.clone(), token);
    // after the tap listens: what each chat said before it (#709)
    let held = held_now(kernel);
    let mut lines = f.lines.lock().expect("lines poisoned");
    let mut phases = f.phases.lock().expect("phases poisoned");
    seed(
        lines.entry(me_key.clone()).or_default(),
        phases.entry(me_key).or_default(),
        held,
    );
}

/// Stop following (the agent list is deleted, or the kernel stops).
pub fn stop(kernel: &Arc<Kernel>, me: &AgentId) {
    let f = follow(kernel);
    if let Some(token) = f.taps.lock().expect("taps poisoned").remove(me.as_str()) {
        kernel.remove_state_subscriber(token);
    }
    f.phases
        .lock()
        .expect("phases poisoned")
        .remove(me.as_str());
    f.lines.lock().expect("lines poisoned").remove(me.as_str());
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The blueprint's agent list: the files agent `files`.
    fn ids() -> Named {
        Named {
            files: Some("files".into()),
        }
    }

    fn emit(at: &str, payload: Value) -> Value {
        json!({"agent_id": at, "kind": "emit", "backlog": 0, "sender": null, "summary": "", "payload": payload})
    }

    #[test]
    fn each_published_change_the_tree_shows_is_named_and_nothing_else() {
        assert_eq!(
            change_of(
                &json!({"agent_id": "c1", "kind": "added", "parent_id": "k"}),
                &ids()
            ),
            Some(Change::Tree)
        );
        assert_eq!(
            change_of(&json!({"agent_id": "c1", "kind": "removed"}), &ids()),
            Some(Change::Tree)
        );
        assert_eq!(
            change_of(
                &json!({"agent_id": "c1", "kind": "updated", "changed": ["next_id"]}),
                &ids()
            ),
            None,
            "a record write by the kernel is no tree change"
        );
        assert_eq!(
            change_of(
                &emit("kernel", json!({"type": "agent_updated", "id": "c1"})),
                &ids()
            ),
            Some(Change::Tree)
        );
        for ty in [
            "peer_connected",
            "socket_closed",
            "bridge_up",
            "bridge_down",
        ] {
            assert_eq!(
                change_of(&emit("web", json!({"type": ty, "guid": "g"})), &ids()),
                None,
                "{ty}: the kernels agent's"
            );
        }
        assert_eq!(
            change_of(
                &emit(
                    "c1",
                    json!({"type": "status", "source": "c1", "phase": "thinking"})
                ),
                &ids()
            ),
            Some(Change::Status {
                agent: "c1".into(),
                phase: "thinking".into(),
                waits: None
            })
        );
        assert_eq!(
            change_of(
                &emit(
                    "c1",
                    json!({"type": LINE_SUMMARY_CHANGED, "source": "c1", "text": "reading the spec", "ts": 12.5})
                ),
                &ids()
            ),
            Some(Change::Line {
                agent: "c1".into(),
                text: "reading the spec".into(),
                ts: 12.5
            })
        );
        assert_eq!(
            change_of(
                &emit(
                    "c1",
                    json!({"type": "inquiry_opened", "re": 4, "asker": "c1", "holder": "c1", "source": "c1", "open": 1})
                ),
                &ids()
            ),
            Some(Change::Inquiries {
                agent: "c1".into(),
                open: 1
            })
        );
        assert_eq!(
            change_of(
                &emit(
                    "files",
                    json!({"type": "changed", "path": "src/a.rs", "kind": "added"})
                ),
                &ids()
            ),
            Some(Change::File {
                path: "src/a.rs".into(),
                change: "added"
            })
        );
        assert_eq!(
            change_of(
                &emit(
                    "files",
                    json!({"type": "changed", "path": "src/a.rs", "kind": "deleted"})
                ),
                &ids()
            ),
            Some(Change::File {
                path: "src/a.rs".into(),
                change: "removed"
            })
        );
        for (ty, phase) in [("job_started", "running"), ("job_done", "done")] {
            assert_eq!(
                change_of(&emit("box", json!({"type": ty, "job_id": 7})), &ids()),
                Some(Change::Job {
                    agent: "box".into(),
                    phase
                })
            );
        }
        for ty in ["output", "progress"] {
            assert_eq!(
                change_of(&emit("box", json!({"type": ty, "job_id": 7})), &ids()),
                None,
                "{ty}: what a job prints is no change"
            );
        }
    }

    #[test]
    fn a_chat_waits_until_its_replies_came() {
        let (waiting, failed) = (WAITING.to_string(), "failed".to_string());
        let says =
            |was: Option<&String>, p: &str, waits, out| shown_phase(was, p.to_string(), waits, out);
        let is = |p: &str| Some(p.to_string());
        assert_eq!(says(None, "done", Some(true), true), is("waiting"));
        assert_eq!(says(None, "done", None, false), is("done"));
        // the last reply woke no pass: the chat waits for nothing; how another one ended stays
        assert_eq!(says(Some(&waiting), "idle", Some(false), false), is("done"));
        assert_eq!(says(Some(&failed), "idle", Some(false), false), None);
        // a resume with nothing held, with a call out and without
        assert_eq!(says(None, "idle", None, true), is("waiting"));
        assert_eq!(says(None, "idle", None, false), is("idle"));
        for p in ["thinking", "streaming", "retrying", "failed", "paused"] {
            assert_eq!(says(Some(&waiting), p, None, true), is(p));
        }
        // what the chat says at the end of a pass
        for (detail, waits) in [(json!({"waits": true}), Some(true)), (json!({}), None)] {
            let ev = json!({"type": "status", "source": "c1", "phase": "done", "detail": detail});
            let change = Change::Status {
                agent: "c1".into(),
                phase: "done".into(),
                waits,
            };
            assert_eq!(change_of(&emit("c1", ev), &ids()), Some(change));
        }
    }

    #[test]
    fn each_chat_keeps_its_last_phase_until_idle() {
        let mut mine = BTreeMap::new();
        // a call's phases, each the chat's last
        for p in ["thinking", "streaming", "retrying"] {
            keep_phase(&mut mine, "c1", p);
            assert_eq!(mine.get("c1").map(String::as_str), Some(p));
        }
        // the ends and a pause stay: the tree shows them until the next call
        for p in ["done", "failed", "paused"] {
            keep_phase(&mut mine, "c1", "thinking");
            keep_phase(&mut mine, "c1", p);
            assert_eq!(mine.get("c1").map(String::as_str), Some(p), "{p} is kept");
        }
        keep_phase(&mut mine, "c2", "done");
        // the next call moves the chat on
        keep_phase(&mut mine, "c1", "thinking");
        assert_eq!(mine.get("c1").map(String::as_str), Some("thinking"));
        // a resume with nothing held: the chat is at rest, another chat keeps its own
        keep_phase(&mut mine, "c1", "idle");
        assert_eq!(
            mine,
            BTreeMap::from([("c2".to_string(), "done".to_string())])
        );
    }

    #[test]
    fn what_a_chat_held_before_the_tap_is_kept_and_only_a_newer_line_replaces_it() {
        let (mut lines, mut phases) = (BTreeMap::new(), BTreeMap::new());
        seed(
            &mut lines,
            &mut phases,
            vec![
                Held {
                    agent: "c1".into(),
                    line: Some(("reading the spec".into(), 10.0)),
                    paused: true,
                },
                Held {
                    agent: "c2".into(),
                    line: None,
                    paused: false,
                },
            ],
        );
        assert_eq!(
            lines,
            BTreeMap::from([(
                "c1".to_string(),
                json!({"text": "reading the spec", "ts": 10.0})
            )])
        );
        assert_eq!(
            phases,
            BTreeMap::from([("c1".to_string(), "paused".to_string())])
        );
        // a line the tap queued before the read is older: not kept
        assert!(!keep_line(&mut lines, "c1", "opening the spec", 9.0));
        assert_eq!(lines["c1"], json!({"text": "reading the spec", "ts": 10.0}));
        // a newer one (or one of the same time) is
        assert!(keep_line(&mut lines, "c1", "writing the fix", 11.0));
        assert!(keep_line(&mut lines, "c1", "testing the fix", 11.0));
        assert_eq!(lines["c1"], json!({"text": "testing the fix", "ts": 11.0}));
        // a phase the tap already heard is newer than the paused flag read after it
        keep_phase(&mut phases, "c1", "thinking");
        seed(
            &mut lines,
            &mut phases,
            vec![Held {
                agent: "c1".into(),
                line: Some(("reading the spec".into(), 10.0)),
                paused: true,
            }],
        );
        assert_eq!(phases["c1"], "thinking");
        assert_eq!(
            lines["c1"],
            json!({"text": "testing the fix", "ts": 11.0}),
            "the older held line does not replace it"
        );
    }

    #[test]
    fn a_copy_a_mirror_or_a_write_in_place_is_no_change() {
        // a call is published as a `send`: the copy of a status read, a listing, a reflect
        for p in [
            json!({"type": "status"}),
            json!({"type": "list", "path": "."}),
            json!({"type": "reflect"}),
        ] {
            assert_eq!(
                change_of(
                    &json!({"agent_id": "c1", "kind": "send", "payload": p}),
                    &ids()
                ),
                None,
                "{p}"
            );
        }
        // a status with no phase is a read's echo, not a moved call
        assert_eq!(
            change_of(
                &emit("c1", json!({"type": "status", "source": "c1"})),
                &ids()
            ),
            None
        );
        // a mirror on a watcher: another agent's status, the asker's copy of a question
        assert_eq!(
            change_of(
                &emit(
                    "w",
                    json!({"type": "status", "source": "c1", "phase": "thinking"})
                ),
                &ids()
            ),
            None
        );
        assert_eq!(
            change_of(
                &emit(
                    "w",
                    json!({"type": LINE_SUMMARY_CHANGED, "source": "c1", "text": "x", "ts": 1.0})
                ),
                &ids()
            ),
            None
        );
        assert_eq!(
            change_of(
                &emit(
                    "w",
                    json!({"type": "inquiry_opened", "re": 4, "asker": "c1", "holder": "c1", "source": "c1", "open": 1})
                ),
                &ids()
            ),
            None,
            "a chat's question mirrored to a watcher"
        );
        assert_eq!(
            change_of(
                &emit(
                    "x",
                    json!({"type": "inquiry_opened", "re": 4, "asker": "c1", "holder": "x"})
                ),
                &ids()
            ),
            None,
            "a question another agent holds is not a chat's"
        );
        // the log the process writes on every call, in place
        assert_eq!(
            change_of(
                &emit(
                    "files",
                    json!({"type": "changed", "path": "team.log", "kind": "modified"})
                ),
                &ids()
            ),
            None
        );
        assert_eq!(
            change_of(
                &emit(
                    "w",
                    json!({"type": "changed", "path": "a", "kind": "added"})
                ),
                &ids()
            ),
            None,
            "another bridge's"
        );
        // the agent list's own publications
        for t in [
            TREE_CHANGED,
            STATUS_CHANGED,
            INQUIRIES_CHANGED,
            FILES_CHANGED,
            LINE_SUMMARY_CHANGED,
        ] {
            assert_eq!(
                change_of(
                    &emit(
                        "agents",
                        json!({"type": t, "agent": "c1", "phase": "x", "text": "x", "ts": 1.0})
                    ),
                    &ids()
                ),
                None,
                "{t}"
            );
        }
    }
}
