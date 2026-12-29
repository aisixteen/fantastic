//! WHICH UI AN AGENT GETS.
//!
//! Selecting an agent in the tree changes the right pane to THAT agent's own
//! interface. An agent that ships a ratatui view (the `ratatui` key of the kernel's
//! `renderer` reply: its bundle's, or its record's `view.ratatui`) draws itself in the
//! ratatui panel. The shell's own terminal is the agent `term`. No handler module is read.
//!
//! Any other agent is NOT an error and NOT a blank pane: it gets the generic panel,
//! which shows the agent's reflect and lets the human call any verb it declares. That is
//! what makes a kernel the shell has never seen usable the day it is written.

pub mod generic;
pub mod ratatui_panel;
pub mod terminal;

use serde_json::Value;

use crate::ev::Cmd;
use fantastic_host::model::AgentId;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PanelKind {
    /// A live byte stream with a takeover mode.
    Terminal,
    /// Anything else: reflect plus verb entry.
    Generic,
    /// Any agent that ships a ratatui view: blocks drawn from data.
    Ratatui,
}

impl PanelKind {
    /// The panel of agent `id`: the terminal the pane shows (`term`, the cell `fantastic run`
    /// made) by its id alone (the PTY it drew, which only this shell knows), else the ratatui panel when
    /// the agent ships a view (`ratatui`), else the generic panel.
    pub fn for_agent(id: &str, term: Option<&str>, ratatui: bool) -> Self {
        if term == Some(id) {
            PanelKind::Terminal
        } else if ratatui {
            PanelKind::Ratatui
        } else {
            PanelKind::Generic
        }
    }

    #[cfg(test)]
    pub fn label(self) -> &'static str {
        match self {
            PanelKind::Terminal => "terminal",
            PanelKind::Generic => "agent",
            PanelKind::Ratatui => "ratatui",
        }
    }
}

/// What a panel needs from the shell each frame. Read-only: a panel mutates
/// itself and pushes commands, and it never reaches the wire.
pub struct Cx<'a> {
    pub agent: &'a AgentId,
    pub store: &'a crate::store::Store,
    pub reflect: Option<&'a Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Handled {
    Yes,
    No,
}

/// What a panel wants polled while it is on screen, so the cadence follows the
/// human's attention rather than a fixed list.
#[derive(Debug, Clone, Default)]
pub struct Needs {
    pub rows: bool,
    pub watch: bool,
}

pub trait Panel {
    fn kind(&self) -> PanelKind;
    /// What this panel wants kept fresh.
    fn needs(&self) -> Needs;
    /// A key, already filtered by focus. Returns whether it was consumed, so an
    /// unhandled key can fall through to the global map.
    fn on_key(&mut self, k: crossterm::event::KeyEvent, cx: &Cx<'_>, out: &mut Vec<Cmd>)
        -> Handled;
    /// A watch frame for this agent. Returns whether the pane must redraw.
    fn on_event(&mut self, payload: &Value, out: &mut Vec<Cmd>) -> bool;
    /// The agent just became the selection.
    fn on_select(&mut self, cx: &Cx<'_>, out: &mut Vec<Cmd>);
    /// Work of this agent ended with no event of its own to say so: what the panel shows of
    /// its state may have been read before that. Default: nothing kept.
    fn on_work_ended(&mut self, _out: &mut Vec<Cmd>) {}
    /// A reply to something this panel asked for. Returns whether it took it.
    ///
    /// This is how a pane shows what a call answered. Sending a verb and seeing
    /// nothing is the worst outcome available: the human cannot tell a refusal
    /// from a success from a dropped keystroke.
    fn on_reply(&mut self, _reply: &Value, _out: &mut Vec<Cmd>) -> bool {
        false
    }
    /// The reply this panel holds to its read of `verb` (an agent view's block that reads it),
    /// if it holds one: what the shell reads of the same rows (#1290).
    fn reply_to(&self, _verb: &str) -> Option<&Value> {
        None
    }
    /// Tab (`forward`) or Shift-Tab pressed while this panel has the focus: move the
    /// focus INSIDE the panel and say so, or say no at its edge (the shell's own ring
    /// goes on from there). Default: no inner focus.
    fn tab(&mut self, _forward: bool) -> bool {
        false
    }
    /// Downcast access, for anything the trait cannot express.
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any;
    /// A TEXT FIELD of this panel is open (being typed into): every key but
    /// Ctrl-C goes to it — no global shortcut (`R`, `?`, Tab, holding `q`)
    /// may swallow a character of what is typed (a key, a URL, a name).
    fn text_input(&self) -> bool {
        false
    }
    /// THE VIEWMODEL STEP for this frame: bring every DERIVED field up to date —
    /// a projected outline, a scroll position clamped to the viewport. The
    /// runtime calls it before every draw, and it is the ONLY place derived state
    /// changes, so what a key acts on is what this step computed, never whatever
    /// a draw happened to leave behind.
    fn layout(&mut self, _area: ratatui::layout::Rect, _cx: &Cx<'_>) {}
    /// THIS VIEW's derived state (a scroll window, a wrap memo): every View —
    /// a terminal, a thin client, anything that shows the shell — keeps its
    /// own, because each has its own size. The ViewModel TAKES it after a
    /// View's pass and PUTS it back before that View's next one (`App::enter`
    /// / `App::leave`); between passes the panel holds its defaults, so a View
    /// it has never shown starts fresh. Shared state (the cursor, the fold,
    /// the rows) never moves. Default: nothing per View.
    fn take_view(&mut self) -> Option<Box<dyn std::any::Any>> {
        None
    }
    fn put_view(&mut self, _view: Box<dyn std::any::Any>) {}
    /// Whether this panel's state HAS a size of its own (a terminal: its PTY and
    /// its screen are one size). Such a panel is laid out only for the
    /// AUTHORITATIVE View (the latest to resize or type); every other View draws
    /// it as it is. Default: no — the panel reflows to any size.
    fn sized(&self) -> bool {
        false
    }
    /// Commands the `layout` step produced (a terminal telling its PTY a new
    /// size). The runtime drains them right after `layout`.
    fn take_cmds(&mut self) -> Vec<Cmd> {
        Vec::new()
    }
    /// THE VIEW. Read-only: it draws the state `layout` left, and changes nothing.
    fn render(&self, f: &mut ratatui::Frame<'_>, area: ratatui::layout::Rect, cx: &Cx<'_>);
    /// One line for the statusline, or nothing.
    /// Whether this panel is animating right now, so the frame loop keeps
    /// drawing it (a `thinking` indicator, a spinner). Default: still.
    fn animating(&self) -> bool {
        false
    }

    fn status(&self, _cx: &Cx<'_>) -> Option<String> {
        None
    }
}

/// Build the panel of `kind` for `agent`; `client` is this shell's client id.
pub fn make(kind: PanelKind, agent: &AgentId, client: &str) -> Box<dyn Panel> {
    match kind {
        PanelKind::Terminal => Box::new(terminal::TerminalPanel::new(agent.clone())),
        PanelKind::Generic => Box::new(generic::GenericPanel::new(agent.clone())),
        PanelKind::Ratatui => Box::new(ratatui_panel::RatatuiPanel::new(agent.clone(), client)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shells_terminal_is_known_by_its_id_alone() {
        assert_eq!(
            PanelKind::for_agent("term", Some("term"), false),
            PanelKind::Terminal
        );
        assert_eq!(
            PanelKind::for_agent("term", Some("term"), true),
            PanelKind::Terminal
        );
        // the terminal is the one the pane shows, not a word
        assert_eq!(
            PanelKind::for_agent("term", Some("shell2"), false),
            PanelKind::Generic
        );
        assert_eq!(
            PanelKind::for_agent("shell2", Some("shell2"), false),
            PanelKind::Terminal
        );
        assert_eq!(
            PanelKind::for_agent("term", None, false),
            PanelKind::Generic
        );
        // Any other command runner is not the shell's terminal.
        assert_eq!(
            PanelKind::for_agent("exec", Some("term"), false),
            PanelKind::Generic
        );
    }

    #[test]
    fn make_builds_a_panel_of_the_requested_kind() {
        let a: AgentId = "x".into();
        let mut labels = std::collections::HashSet::new();
        for k in [PanelKind::Terminal, PanelKind::Generic, PanelKind::Ratatui] {
            assert_eq!(make(k, &a, "me_tab").kind(), k);
            assert!(labels.insert(k.label()), "{}", k.label());
        }
        let n = make(PanelKind::Ratatui, &a, "me_tab").needs();
        assert!(!n.rows && n.watch);
    }

    #[test]
    fn an_agent_with_a_view_gets_the_ratatui_panel_any_other_the_generic_one() {
        assert_eq!(
            PanelKind::for_agent("x", Some("term"), true),
            PanelKind::Ratatui
        );
        assert_eq!(
            PanelKind::for_agent("x", Some("term"), false),
            PanelKind::Generic
        );
    }
}
