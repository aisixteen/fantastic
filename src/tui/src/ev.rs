//! THE MESSAGE ALPHABET. Everything that can happen to this shell is one of
//! these, and everything the shell wants done is a `Cmd`.
//!
//! The rule this file exists to enforce: **a key handler and a panel never
//! await.** They push a `Cmd` and return. One task owns the wire, turns a `Cmd`
//! into a request and posts the reply back as a `Got`. That is why a slow kernel
//! can never freeze a keystroke, and why there is exactly one place to look when
//! a request goes missing.

// THE WATCH LEG: `Cmd::Watch(agent)` registers a synthesized reader inbox per
// watched agent (a watch frame carries no source id) and `Kernel::watch`es the
// agent into it; each mirrored payload arrives as `LinkEv::AgentEvent`. Its
// first consumer is the in-app terminal.

use serde_json::Value;

use fantastic_host::model::{AgentId, KernelErr, Record, Row, StateEvent, TreeNode};

/// Everything the main loop selects over.
#[derive(Debug)]
pub enum Ev {
    /// The terminal. Crossterm's types STOP HERE — no pane sees a raw event
    /// without going through the keymap first.
    Term(crossterm::event::Event),
    Link(LinkEv),
    Got(Got),
    /// A loud message from a task that holds no `App`: a boot note, a refusal a
    /// runner could not attribute. It lands in the note list like any other
    /// failure.
    Note(String),
    /// A boot step the command line asked for (`ai BACKEND …`, `run COMMAND…`) came to its
    /// end: said by the ViewModel, which stops the run when it failed.
    Boot {
        step: BootStep,
        result: Result<String, String>,
    },
    /// The `web` boot settled (#920: the boot does not wait for it): the canvas's URLs when
    /// the command line asked for the canvas, or why there are none.
    Served(Result<Option<crate::kern::web::Urls>, String>),
    /// The kernel is up and its agents booted (#920: the boot does not wait for it), or why
    /// it is not.
    Started(Result<Started, String>),
}

/// The host a boot started ([`Ev::Started`]).
#[derive(Clone)]
pub struct Started(pub std::sync::Arc<fantastic_host::Host>);

impl std::fmt::Debug for Started {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Started({})", self.0.root)
    }
}

/// Which boot step a [`Ev::Boot`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BootStep {
    /// `ai BACKEND …`: the root AI.
    Ai,
    /// `run COMMAND…`: the command in the terminal or a canvas cell.
    Run,
}

/// What the kernel pushes at this shell while it runs. Both of these are FACTS
/// rather than timers: the row tail fires because rows were appended, the state
/// event because something was dispatched.
#[derive(Debug)]
pub enum LinkEv {
    State(StateEvent),
    /// The kernel appended rows to this agent. Pushed by its own row tail, so the
    /// shell re-reads exactly when something happened and never on a guess.
    RowsMoved {
        agent: AgentId,
    },
    /// A payload an agent received, from its inbox watch.
    AgentEvent {
        agent: AgentId,
        payload: Value,
    },
}

/// A reply to a `Cmd`. Note what is ABSENT: nothing here is a "pending" or an
/// "answer". A question to the human is just a row, and being asked is a QUERY
/// over rows, so there is no ticket state to keep and no future to park.
#[derive(Debug)]
pub enum Got {
    RootReflect {
        id: AgentId,
        runtime: String,
        /// `None` means NO STORE IS WIRED, which the statusline must say out
        /// loud: rows will not survive a restart.
        provider: Option<String>,
        guid: Option<String>,
    },
    Tree(TreeNode),
    /// The in-app terminal's pane has a PTY job to draw: a fresh one, or a live
    /// one re-attached with what it printed so far (`kern/terminal`).
    TermAttached {
        agent: AgentId,
        job_id: i64,
        replay: String,
    },
    /// The terminal cell `run COMMAND…` made without the canvas (`kern/terminal::run_cell`):
    /// the pane shows it.
    RunCell(AgentId),
    Agents {
        records: Vec<Record>,
    },
    Ps(Vec<fantastic_host::model::Task>),
    /// `full` tells the store to rebuild its order rather than append.
    Rows {
        agent: AgentId,
        rows: Vec<Row>,
        full: bool,
        /// Where the next read of the agent goes on from.
        next: fantastic_host::model::RowsAfter,
    },
    Reflect {
        agent: AgentId,
        reply: Value,
    },
    /// The kernel's `renderer` answer for `agent`: the text of its ratatui view, when it
    /// ships one (its bundle's, or its record's `view.ratatui`).
    Renderer {
        agent: AgentId,
        ratatui: Option<String>,
    },
    Sent {
        target: AgentId,
        reply: Value,
    },
    /// The backends this build links.
    Backends(Vec<fantastic_setup::setup::Backend>),
    /// Where provider keys are kept: the mode (`None` until chosen) and where
    /// that is, in words — or why it cannot be read.
    KeyMode(Result<(Option<String>, String), String>),
    /// The user's saved set-ups, or why they cannot be read.
    Saved(Result<fantastic_setup::saved::Shelf, String>),
    /// What the set-up page's last act came to (a saved edit, a default).
    Setup(Result<String, String>),
    /// The stored keys' refs and hosts (never values), for the set-up page.
    Keys(Result<Vec<(String, String)>, String>),
    /// The set-up page made an AI agent: its id (selected, its chat opened) —
    /// or why not.
    Created(Result<String, String>),
    /// A REFUSAL IS DATA. The kernel's `{"error":…,"reason":…}` is not an
    /// exception to swallow — it is the answer, and it renders where the request
    /// was made so the human sees which grant is missing.
    Refused {
        what: What,
        err: KernelErr,
    },
}

/// Which request a refusal belongs to, so the pane that asked is the pane that
/// shows the answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What {
    RootReflect,
    Tree,
    Agents,
    Ps,
    Rows,
    Reflect,
    Send,
    /// The shell's own housekeeping (terminals, keys, set-ups).
    Act,
}

/// Outbound intents.
#[derive(Debug, Clone)]
pub enum Cmd {
    RootReflect,
    Tree,
    Agents,
    Ps,
    /// `full: true` re-reads the conversation from row zero; otherwise only the
    /// rows AFTER `after` (where the last read of the agent ended: its own rows by
    /// position, the execution rows by id) are read — an agent's history only grows,
    /// and re-reading all of it on every tick made each read cost the whole log
    /// (8 MB for a busy root).
    Rows {
        agent: AgentId,
        full: bool,
        after: Option<fantastic_host::model::RowsAfter>,
    },
    Reflect {
        agent: AgentId,
    },
    /// Ask the kernel's `renderer` verb for `agent`'s ratatui view (as the operator, like
    /// every read this shell makes).
    Renderer {
        agent: AgentId,
    },
    /// Send the call a view's `subscribe` names to `agent`, with `$watcher` filled by
    /// this shell's row inbox.
    Subscribe {
        agent: AgentId,
        call: fantastic_ratatui::Call,
    },
    /// THE ONE ACT PATH. One call `payload` to `target`. A message (`send`) is the
    /// person's: it goes through the TUI's channel agent, which sends it as itself
    /// (#1260); any other verb (the raw verb console, a view's read) goes out from this
    /// terminal, the operator (#1270: the person is outside the kernel).
    ///
    /// An ANSWER to a question is not a distinct command: it is this, with `re`
    /// set in the payload to the id of the row that asked.
    Send {
        target: AgentId,
        payload: Value,
    },
    /// Keystrokes typed into a terminal job: a `write` act, the person's, through the
    /// TUI's channel (#1260), kept in order per agent by the runner.
    Typed {
        target: AgentId,
        job_id: i64,
        data: String,
    },
    Watch(AgentId),
    /// A stream consumer's own housekeeping — a flow-control `ack`, a
    /// `resize` — sent as OPERATOR. It is what a reader does to keep reading,
    /// like drawing a reflect, not something the human did, so it earns no
    /// act row per chunk.
    Stream {
        agent: AgentId,
        payload: Value,
    },
    /// Attach the pane to terminal `agent` at this size (its live job, or its program
    /// started). See `kern/terminal`.
    OpenTerminal {
        agent: AgentId,
        cols: u16,
        rows: u16,
    },
    /// The pane on terminal `agent` closed: its watch goes; the agent and its job stay.
    CloseTerminal {
        agent: AgentId,
    },
    /// The backends this build links, for the set-up page.
    Backends,
    /// Where provider keys are kept (`fantastic-setup/keys`).
    KeyMode,
    /// The stored keys' refs (`fantastic-setup/keys`), for the set-up page's key choice.
    Keys,
    /// The user's saved set-ups (`fantastic-setup/saved`).
    Saved,
    /// Make saved set-up `name` the default for new AI agents; `None` clears it.
    Prefer {
        name: Option<String>,
    },
    /// THE WIZARD (`fantastic-setup/wizard`): a NEW provider's details → its key, saved
    /// set-up `name`, and an AI agent from it.
    WizardCreate {
        name: String,
        module: String,
        /// field texts by name (`endpoint`, `model`, the backend's own)
        texts: serde_json::Map<String, Value>,
        key: Option<fantastic_setup::wizard::KeyIn>,
    },
    /// An AI agent from saved set-up `name`.
    WizardFromSaved {
        name: String,
    },
    /// Saved set-up `name`'s fields rewritten (and a key, when pasted).
    WizardSaveEdit {
        name: String,
        module: String,
        texts: serde_json::Map<String, Value>,
        key: Option<fantastic_setup::wizard::KeyIn>,
    },
    Quit,
}

impl Cmd {
    /// What a refusal to this command should be filed under.
    pub fn what(&self) -> What {
        match self {
            Cmd::RootReflect => What::RootReflect,
            Cmd::Tree => What::Tree,
            Cmd::Agents => What::Agents,
            Cmd::Ps => What::Ps,
            Cmd::Rows { .. } => What::Rows,
            Cmd::Reflect { .. } | Cmd::Renderer { .. } => What::Reflect,
            Cmd::Send { .. } | Cmd::Typed { .. } => What::Send,
            Cmd::Watch(_) | Cmd::Subscribe { .. } | Cmd::Quit => What::Ps,
            Cmd::Stream { .. } => What::Send,
            Cmd::OpenTerminal { .. } | Cmd::CloseTerminal { .. } => What::Act,
            Cmd::Backends | Cmd::Keys | Cmd::KeyMode | Cmd::Saved | Cmd::Prefer { .. } => What::Act,
            Cmd::WizardCreate { .. } | Cmd::WizardFromSaved { .. } | Cmd::WizardSaveEdit { .. } => {
                What::Act
            }
        }
    }

    /// TRUE if this command changes the kernel. Acts carry an execution id so a
    /// retry after a dropped link JOINS the original instead of running twice,
    /// and acts get no client-side timeout. Reads get neither.
    pub fn is_act(&self) -> bool {
        matches!(self, Cmd::Send { .. } | Cmd::Typed { .. })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_are_not_acts() {
        for c in [
            Cmd::Tree,
            Cmd::Agents,
            Cmd::Ps,
            Cmd::Rows {
                agent: "ai".into(),
                full: true,
                after: None,
            },
        ] {
            assert!(!c.is_act(), "{c:?} must not carry an execution id");
        }
    }

    #[test]
    fn every_mutation_is_an_act() {
        let send = Cmd::Send {
            target: "ai".into(),
            payload: json!({"type":"send","text":"hi"}),
        };
        assert!(send.is_act());
    }

    #[test]
    fn an_answer_is_an_ordinary_send() {
        // The async law: no `answer` verb exists. Answering a question is a send
        // that points back at the row which asked.
        let answer = Cmd::Send {
            target: "ai".into(),
            payload: json!({"type":"send","text":"8080","re":425}),
        };
        assert_eq!(answer.what(), What::Send);
        assert!(answer.is_act());
    }
}
