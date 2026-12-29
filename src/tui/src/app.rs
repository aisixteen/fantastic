//! ALL THE STATE, IN ONE PLACE, ON ONE STACK.
//!
//! No `Arc`, no `Mutex`, no interior mutability. One task owns this struct and
//! every other task talks to it by sending an `Ev`. That is what makes the render
//! path unable to block: there is nothing here to await on.
//!
//! The shape of the shell: the left pane is the WHOLE kernel tree, and selecting
//! an agent changes the right pane to that agent's own UI. A panel is kept per
//! agent for the life of the session, so scroll, pins and zoom survive switching
//! away and back.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::Instant;

use serde_json::{json, Value};

use crate::ev::{Cmd, Ev, Got, LinkEv, What};
use crate::panel::ratatui_panel::RatatuiPanel;
use crate::panel::{self, Cx, Panel, PanelKind};
use crate::store::Store;
use crate::ui::composer::{Composer, Draft, Mode};
use crate::ui::layout::{COMPOSER_H, STATUS_H, TITLE_H};
use crate::ui::left::agents::tree::TreeRow;
use fantastic_host::model::{AgentId, KernelErr, Record, RowId, Task, TreeNode};
use fantastic_host::ClientCfg;

/// Where keys go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    /// The kernel list beside the agent list (`ui/left/kernels.rs`).
    Kernels,
    Tree,
    Panel,
    /// The open question of the selected chat, in its view (#1260).
    Asks,
    Composer,
    /// The in-app terminal below the page has the keyboard.
    Term,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Link {
    Down { why: String },
    Up,
}

/// The agent the terminal pane shows: the cell `fantastic run COMMAND` made; none while the
/// pane is closed. No id is known ahead.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Named {
    /// The terminal the pane shows.
    pub term: Option<AgentId>,
}

impl Named {
    /// Is `id` the terminal the pane shows?
    pub fn is_term(&self, id: &str) -> bool {
        self.term.as_deref() == Some(id)
    }
}

/// The verbs THIS shell's own reads send (as operator): their traffic never
/// re-arms a read — a read publishes, and re-reading on it would loop.
const OWN_READS: [&str; 3] = ["read", "rows", "reflect"];

pub struct App {
    pub cfg: ClientCfg,
    pub link: Link,
    /// The terminal the pane shows.
    pub named: Named,

    // ── what the kernel is ───────────────────────────────────────────────
    pub root_id: AgentId,
    pub runtime: String,
    pub guid: Option<String>,
    pub tree: Option<TreeNode>,
    pub records: BTreeMap<AgentId, Record>,
    pub reflects: HashMap<AgentId, Value>,
    /// The whole screen as the last frame laid it out.
    pub screen: ratatui::layout::Rect,
    /// Which of the agent list's three views is on (`ui/left/agents/side.rs`).
    pub side: crate::ui::left::agents::side::SideView,
    /// The view the rail collapsed from, for `>`.
    pub side_before_rail: crate::ui::left::agents::side::SideView,
    /// FLAT: how many plumbing agents fold into `+ N system`.
    pub system_folded: usize,
    /// The persistence provider's id, from the root reflect: plumbing, so FLAT
    /// folds it.
    pub provider: Option<AgentId>,
    /// The recipe the screen opens on (the last one named), taken on the
    /// first tree.
    pub want: Option<crate::recipe::Recipe>,
    /// A pane was opened on `run`'s cell: hand its terminal the keyboard once it exists.
    pub term_opening: bool,

    // ── the tree pane ────────────────────────────────────────────────────
    pub collapsed: HashSet<AgentId>,
    pub trows: Vec<TreeRow>,
    pub sel: usize,
    /// The kernel list's highlighted row.
    pub ksel: usize,
    pub filter: Option<String>,
    pub filtering: bool,

    // ── the live picture ─────────────────────────────────────────────────
    pub store: Store,
    pub tasks: Vec<Task>,
    /// The questions the chats ask the person (#1260).
    pub asks: crate::asks::Asks,
    /// What each chat's own calls run (#1290): its exec jobs and monitors, from the rows its
    /// view reads.
    pub runs: crate::runs::Runs,
    /// Agents whose work finished since the last look, so the tree can show a
    /// settled agent differently from an idle one.
    pub done: HashSet<AgentId>,
    /// Agents that ship a ratatui view, parsed or not (the panel choice reads it).
    pub ratatui: HashSet<AgentId>,
    /// Each such agent's view as the kernel answered it: parsed, or why it did not.
    views: HashMap<AgentId, Result<fantastic_ratatui::RatatuiView, String>>,
    /// What each agent was when its view was asked for (its handler module and its
    /// record's `view`): a change asks again.
    renderer_asked: HashMap<AgentId, (Option<String>, Option<Value>)>,
    /// The `subscribe` call already sent to each agent, so a view read again sends none twice.
    subscribed: HashMap<AgentId, fantastic_ratatui::Call>,

    // ── the right pane ───────────────────────────────────────────────────
    pub panels: HashMap<AgentId, Box<dyn Panel>>,
    pub focus: Focus,
    pub composer: Composer,
    /// Each agent's unsent line while another is selected (#1251 step 3), and the agent the
    /// composer's line now belongs to: a switch keeps the line, a switch back restores it.
    drafts: HashMap<AgentId, Draft>,
    draft_of: Option<AgentId>,

    // ── chrome ───────────────────────────────────────────────────────────
    /// Loud failures, in the order they happened. Never a modal, never dropped.
    pub notes: Vec<String>,
    pub help: bool,
    pub dirty: bool,
    /// Set by `R` (the human asks): the next read of every hot agent is a full one.
    pub stale: bool,
    pub quit: bool,
    /// The event being applied came from a THIN CLIENT's View (`share`): a quit
    /// gesture then detaches that client instead of ending the kernel. Set while that
    /// View is drawn too: its help says so.
    pub remote: bool,
    /// Set by `leave` under `remote`; the ViewModel detaches the client.
    pub detach: bool,
    pub mouse: bool,
    /// `Ctrl-A` armed for one key.
    pub prefix: bool,
    pub last_ctrl_c: Option<Instant>,
    pub last_q: Option<Instant>,
    pub q_streak: u8,

    // ── outbound ─────────────────────────────────────────────────────────
    out: Vec<Cmd>,
    last_rows: HashMap<AgentId, Instant>,
    /// Per agent, where the last read that RETURNED ended — the cursor the next
    /// incremental read continues from ([`fantastic_host::model::RowsAfter`]: the
    /// agent's own rows by position, the execution rows by id). Kept apart from the
    /// pane store, which keeps only the rows a panel draws.
    row_cursor: HashMap<AgentId, fantastic_host::model::RowsAfter>,
    /// Agents whose row read is in flight: no second read is issued until its
    /// answer lands (a slow first read would otherwise be repeated, cursorless,
    /// on every tick — measured 3× a 9 MB read while a canvas loaded).
    rows_inflight: HashSet<AgentId>,
    last_ps: Option<Instant>,
    /// The chat whose jobs and monitors were last read where they run (#1290), and whether
    /// its rows changed what it runs since: its list is read again.
    runs_of: Option<AgentId>,
    runs_due: bool,
    /// A chat's question opened or closed since the open ones were asked for: they are read
    /// again (one read at a time, so an older answer never lands over a newer one).
    pub(crate) asks_due: bool,
    asks_inflight: bool,
    last_tree: Option<Instant>,
    reflect_asked: HashSet<AgentId>,
    watched: HashSet<AgentId>,
}

/// One View's derived state, held by the ViewModel between that View's
/// passes: its screen (what a click hit-tests against) and each panel's own
/// slice (`Panel::take_view`). Every View is arbitrary — a terminal of any
/// size, a thin client, anything that shows the shell — and owns one of these.
#[derive(Default)]
pub struct ViewSlots {
    screen: ratatui::layout::Rect,
    panels: HashMap<AgentId, Box<dyn std::any::Any>>,
}

impl App {
    pub fn new() -> Self {
        Self {
            cfg: ClientCfg::here(),
            link: Link::Down {
                why: "probing".into(),
            },
            named: Named::default(),
            root_id: String::new(),
            runtime: String::new(),
            guid: None,
            tree: None,
            records: BTreeMap::new(),
            reflects: HashMap::new(),
            collapsed: HashSet::new(),
            trows: Vec::new(),
            sel: 0,
            ksel: 0,
            filter: None,
            filtering: false,
            store: Store::default(),
            tasks: Vec::new(),
            asks: crate::asks::Asks::default(),
            runs: crate::runs::Runs::default(),
            done: HashSet::new(),
            ratatui: HashSet::new(),
            views: HashMap::new(),
            renderer_asked: HashMap::new(),
            subscribed: HashMap::new(),
            panels: HashMap::new(),
            focus: Focus::Tree,
            screen: ratatui::layout::Rect::default(),
            term_opening: false,
            want: None,
            side: Default::default(),
            side_before_rail: Default::default(),
            system_folded: 0,
            provider: None,
            composer: Composer::default(),
            drafts: HashMap::new(),
            draft_of: None,
            notes: Vec::new(),
            help: false,
            dirty: true,
            stale: false,
            quit: false,
            remote: false,
            detach: false,
            // ON by default: clicks focus. Ctrl-A m turns it off for native copy.
            mouse: true,
            prefix: false,
            last_ctrl_c: None,
            last_q: None,
            q_streak: 0,
            out: Vec::new(),
            last_rows: HashMap::new(),
            row_cursor: HashMap::new(),
            rows_inflight: HashSet::new(),
            last_ps: None,
            runs_of: None,
            runs_due: false,
            asks_due: false,
            asks_inflight: false,
            last_tree: None,
            reflect_asked: HashSet::new(),
            watched: HashSet::new(),
        }
    }

    pub fn push(&mut self, c: Cmd) {
        self.out.push(c);
    }

    /// The queue the runner gets.
    pub fn drain_cmds(&mut self) -> Vec<Cmd> {
        std::mem::take(&mut self.out)
    }

    /// Select agent `agent` in the tree: a filter that hides it is dropped, a collapsed
    /// ancestor opened. False (and said) when it is not in the tree.
    pub(crate) fn reveal(&mut self, agent: &AgentId) -> bool {
        let agent = agent.clone();
        if !self.trows.iter().any(|r| r.id == agent) {
            self.filter = None;
            self.filtering = false;
            if let Some(t) = &self.tree {
                for id in ancestors(t, &agent) {
                    self.collapsed.remove(&id);
                }
            }
            self.reflow();
        }
        let Some(i) = self.trows.iter().position(|r| r.id == agent) else {
            self.note(format!("{agent} is not in the tree yet."));
            return false;
        };
        self.sel = i;
        let kind = self.trows[i].kind;
        self.select(agent, kind);
        self.dirty = true;
        true
    }

    /// Open the screen on a recipe. `canvas`: the web host (found by its bundle, #920). `run`:
    /// the cell it made.
    fn open_recipe(&mut self, r: crate::recipe::Recipe) {
        use crate::recipe::Recipe;
        use fantastic_host::find;
        let at =
            |id: Option<&AgentId>| id.and_then(|id| self.trows.iter().position(|t| &t.id == id));
        let (target, focus) = match r {
            Recipe::Canvas => (at(self.of_bundle(find::WEB).first()), Focus::Panel),
            // the cell `run` made: its pane opens once it is made (`Got::RunCell`)
            Recipe::Run => {
                if self.named.term.is_none() {
                    return;
                }
                (at(self.named.term.as_ref()), Focus::Term)
            }
        };
        let Some(i) = target else {
            self.note(format!("{r:?}: nothing to open"));
            return;
        };
        self.sel = i;
        let (id, kind) = (self.trows[i].id.clone(), self.trows[i].kind);
        self.select(id, kind);
        self.focus = focus;
        self.dirty = true;
    }

    /// The agents of bundle `bundle` in the tree, in id order (#920: found by what they are).
    pub(crate) fn of_bundle(&self, bundle: &str) -> Vec<AgentId> {
        let mut out: Vec<AgentId> = self
            .modules()
            .into_iter()
            .filter(|(_, m)| m == bundle)
            .map(|(id, _)| id)
            .collect();
        out.sort();
        out
    }

    /// Every agent's handler module, from the tree.
    pub(crate) fn modules(&self) -> HashMap<AgentId, String> {
        let mut flat = Vec::new();
        if let Some(t) = &self.tree {
            t.walk(0, &mut flat);
        }
        flat.into_iter()
            .filter_map(|(n, _)| n.handler_module.clone().map(|m| (n.id.clone(), m)))
            .collect()
    }

    /// Is the in-app terminal an agent in the tree right now?
    pub fn term_open(&self) -> bool {
        self.named
            .term
            .as_ref()
            .is_some_and(|t| self.panels.contains_key(t))
    }

    /// Show terminal `term` in the pane: any other pane it had goes, and the pane attaches.
    fn open_term(&mut self, term: AgentId) {
        self.drop_term_pane(&term);
        self.named.term = Some(term.clone());
        let (cols, rows) = self.term_size();
        self.term_opening = true;
        self.push(Cmd::OpenTerminal {
            agent: term,
            cols,
            rows,
        });
    }

    /// `term`'s pane goes, with its watch.
    fn drop_term_pane(&mut self, term: &AgentId) {
        self.panels.remove(term);
        self.watched.remove(term);
        self.reflect_asked.remove(term);
        if self.focus == Focus::Term {
            self.focus = Focus::Tree;
        }
    }

    /// The size the terminal pane will be drawn at, so a shell started at it
    /// does not redraw its first prompt on a resize.
    fn term_size(&self) -> (u16, u16) {
        let body = self
            .screen
            .height
            .saturating_sub(COMPOSER_H + STATUS_H + TITLE_H);
        let rows = (body * 45 / 100)
            .max(8)
            .min(body.saturating_sub(4))
            .saturating_sub(1)
            .max(1);
        let cols = self
            .screen
            .width
            .saturating_sub(crate::ui::left::sidebar::width(self))
            .max(20);
        (cols, rows)
    }

    /// The tree just changed: the terminal being opened gets its pane and its watch; the
    /// pane's terminal that vanished loses them.
    fn sync_term(&mut self) {
        let Some(term) = self.named.term.clone() else {
            return;
        };
        let exists = self.all_agents().contains(&term);
        if !exists {
            if self.term_open() {
                self.drop_term_pane(&term);
            }
            if !self.term_opening {
                self.named.term = None;
            }
            return;
        }
        if self.term_opening && !self.term_open() {
            self.select(term.clone(), PanelKind::Terminal);
            if !self.reflect_asked.contains(&term) {
                self.reflect_asked.insert(term.clone());
                self.push(Cmd::Reflect {
                    agent: term.clone(),
                });
            }
        }
        if self.term_opening {
            self.term_opening = false;
            self.focus = Focus::Term;
            if let Some(p) = self.panels.get_mut(&term) {
                if let Some(t) = p
                    .as_any_mut()
                    .downcast_mut::<crate::panel::terminal::TerminalPanel>()
                {
                    t.takeover = true;
                }
            }
        }
    }

    /// Every agent id in the tree, collapsed or not.
    pub fn all_agents(&self) -> Vec<AgentId> {
        let mut flat = Vec::new();
        if let Some(t) = &self.tree {
            t.walk(0, &mut flat);
        }
        flat.into_iter()
            .filter(|(n, _)| n.handler_module.is_some())
            .map(|(n, _)| n.id.clone())
            .collect()
    }

    /// A loud failure. Kept, not replaced: a second problem does not erase the
    /// first, and the statusline pages through them.
    pub fn note(&mut self, s: impl Into<String>) {
        let s = s.into();
        if self.notes.last() != Some(&s) {
            self.notes.push(s);
        }
        self.dirty = true;
    }

    /// ENTER a View: its derived state goes back where the layout and the keys
    /// read it. Paired with [`App::leave`].
    pub fn enter(&mut self, mut v: ViewSlots) {
        self.screen = v.screen;
        for (id, p) in self.panels.iter_mut() {
            if let Some(s) = v.panels.remove(id) {
                p.put_view(s);
            }
        }
    }

    /// LEAVE the current View: its derived state comes out, the panels keep
    /// their defaults until the next `enter`.
    pub fn leave(&mut self) -> ViewSlots {
        ViewSlots {
            screen: std::mem::take(&mut self.screen),
            panels: self
                .panels
                .iter_mut()
                .filter_map(|(id, p)| p.take_view().map(|s| (id.clone(), s)))
                .collect(),
        }
    }

    /// A quit gesture: it ends the shell (and the kernel) when it comes from the
    /// owner's own terminal, and only DETACHES a thin client's View.
    pub fn quit_or_detach(&mut self) {
        if self.remote {
            self.detach = true;
        } else {
            self.quit = true;
        }
    }

    /// TRUE while something on screen is a function of the clock rather than of
    /// state. Everything here animates continuously, so the frame clock draws it
    /// unconditionally; the live shell stays event-driven and costs nothing idle.
    pub fn animating(&self) -> bool {
        self.selected()
            .and_then(|id| self.panels.get(id))
            .is_some_and(|p| p.animating())
    }

    pub fn selected(&self) -> Option<&AgentId> {
        self.trows.get(self.sel).map(|r| &r.id)
    }

    /// THE COMPOSER FOLLOWS THE SELECTION (#1251 step 3): the line typed for one agent is
    /// kept while another is selected and comes back when it is selected again. Run by the
    /// ViewModel step of every pass (`ui::frame::layout`) and before a send.
    pub fn composer_follows(&mut self) {
        let now = self.selected().cloned();
        if now == self.draft_of {
            return;
        }
        if let Some(was) = self.draft_of.take() {
            if let Some(d) = self.composer.stash() {
                self.drafts.insert(was, d);
            }
        }
        // a locked composer takes no line back: the draft stays held for later
        if self.composer.mode != Mode::Locked {
            if let Some(d) = now.as_ref().and_then(|a| self.drafts.remove(a)) {
                self.composer.restore(d);
            }
        }
        self.draft_of = now;
    }

    /// The `@` palette moved the selection to the agent it names: the line typed so far
    /// goes WITH it (addressing an agent is selecting it, so the message is now that
    /// agent's), not left behind as the old agent's draft. A line already held for the
    /// named agent is kept in the shared history, so Up still brings it back.
    pub fn composer_retarget(&mut self) {
        let now = self.selected().cloned();
        if let Some(old) = now.as_ref().and_then(|a| self.drafts.remove(a)) {
            self.composer.keep_in_history(&old.text);
        }
        self.draft_of = now;
    }

    /// An agent gone from the tree takes its held line with it.
    fn prune_drafts(&mut self) {
        let Some(t) = &self.tree else { return };
        let mut all = Vec::new();
        t.walk(0, &mut all);
        let live: HashSet<&AgentId> = all.iter().map(|(n, _)| &n.id).collect();
        self.drafts.retain(|a, _| live.contains(a));
    }

    pub fn selected_kind(&self) -> PanelKind {
        self.trows
            .get(self.sel)
            .map(|r| r.kind)
            .unwrap_or(PanelKind::Generic)
    }

    /// The context a panel renders from. Borrows; copies nothing.
    pub fn cx<'a>(&'a self, agent: &'a AgentId) -> Cx<'a> {
        Cx {
            agent,
            store: &self.store,
            reflect: self.reflects.get(agent),
        }
    }

    /// Make the panel for an agent if it does not exist yet, and tell it it was
    /// selected. Panels persist for the session so the human's view state does.
    pub fn select(&mut self, agent: AgentId, kind: PanelKind) {
        let fresh = !self.panels.contains_key(&agent);
        if fresh {
            let mut p = panel::make(kind, &agent, &self.cfg.client_id);
            if let (Some(r), Some(v)) = (
                p.as_any_mut().downcast_mut::<RatatuiPanel>(),
                self.views.get(&agent),
            ) {
                r.set_view(v.clone(), &mut self.out);
            }
            self.panels.insert(agent.clone(), p);
        }
        // Take the panel out so `self` can be borrowed for the context.
        let Some(mut p) = self.panels.remove(&agent) else {
            return;
        };
        let mut out = Vec::new();
        {
            let cx = self.cx(&agent);
            p.on_select(&cx, &mut out);
        }
        self.panels.insert(agent, p);
        self.out.extend(out);
        self.dirty = true;
    }

    /// Ask the kernel for the view of every agent in the tree whose view was not asked for
    /// yet, or whose handler module or record `view` changed since it was.
    fn ask_renderers(&mut self) {
        let mut flat = Vec::new();
        if let Some(t) = &self.tree {
            t.walk(0, &mut flat);
        }
        for (node, _) in flat {
            let Some(module) = node.handler_module.clone() else {
                continue;
            };
            let now = (
                Some(module),
                self.records
                    .get(&node.id)
                    .and_then(|r| r.meta.get("view").cloned()),
            );
            if self.renderer_asked.get(&node.id) != Some(&now) {
                self.renderer_asked.insert(node.id.clone(), now);
                self.out.push(Cmd::Renderer {
                    agent: node.id.clone(),
                });
            }
        }
    }

    /// The kernel answered an agent's view (`None`: it ships none). An open panel takes the
    /// new view; a generic panel left over from before it was known is dropped, so the
    /// next selection builds the right one; a view that subscribes is sent its call once.
    fn on_renderer(&mut self, agent: AgentId, ratatui: Option<String>) {
        match ratatui.as_deref().map(fantastic_ratatui::parse) {
            None => {
                self.views.remove(&agent);
                self.ratatui.remove(&agent);
                self.subscribed.remove(&agent);
            }
            Some(parsed) => {
                if let Some(call) = parsed.as_ref().ok().and_then(|v| v.subscribe.clone()) {
                    if self.subscribed.get(&agent) != Some(&call) {
                        self.subscribed.insert(agent.clone(), call.clone());
                        self.out.push(Cmd::Subscribe {
                            agent: agent.clone(),
                            call,
                        });
                    }
                }
                self.ratatui.insert(agent.clone());
                self.views.insert(agent.clone(), parsed);
            }
        }
        let gone = !self.ratatui.contains(&agent);
        let stale = self.panels.get(&agent).map(|p| p.kind()).is_some_and(|k| {
            (k == PanelKind::Generic && !gone) || (k == PanelKind::Ratatui && gone)
        });
        if stale {
            self.panels.remove(&agent);
        } else if let (Some(p), Some(v)) = (self.panels.get_mut(&agent), self.views.get(&agent)) {
            if let Some(r) = p.as_any_mut().downcast_mut::<RatatuiPanel>() {
                r.set_view(v.clone(), &mut self.out);
            }
        }
        self.reflow();
        if let Some(a) = self.selected().cloned().filter(|a| stale && *a == agent) {
            let k = self.selected_kind();
            self.select(a, k);
        }
        self.dirty = true;
    }

    /// Re-flatten the tree. Called whenever anything it reads changes, because the
    /// flattened list is a projection and keeping it stale would show a kernel
    /// that no longer exists.
    pub fn reflow(&mut self) {
        let keep = self.selected().cloned();
        (self.trows, self.system_folded) = crate::ui::left::agents::rows(self);
        // The selection follows the AGENT, not the index: a new agent appearing
        // above it must not move the human's cursor onto something else. A
        // filter that hides it lands on the best match: the exact id, else the
        // first row, never whatever now sits at the old index.
        let kept = keep.and_then(|id| self.trows.iter().position(|r| r.id == id));
        self.sel = match (kept, self.filter.as_deref()) {
            (Some(i), _) => i,
            (None, Some(f)) => self
                .trows
                .iter()
                .position(|r| r.id.eq_ignore_ascii_case(f))
                .unwrap_or(0),
            (None, None) => self.sel.min(self.trows.len().saturating_sub(1)),
        };
        self.dirty = true;
    }

    // ── events ───────────────────────────────────────────────────────────

    pub fn apply(&mut self, ev: Ev) {
        match ev {
            Ev::Term(e) => crate::keys::handle(self, e),
            Ev::Link(l) => self.on_link(l),
            Ev::Got(g) => self.on_got(g),
            Ev::Note(n) => self.note(n),
            // said by the ViewModel, which owns the boot flags
            Ev::Boot { .. } | Ev::Served(_) | Ev::Started(_) => {}
        }
    }

    fn on_link(&mut self, l: LinkEv) {
        match l {
            LinkEv::State(e) => {
                // THIS shell's own reads publish too: never let them re-arm a read
                // (the loop that kept an idle canvas reading ~3×/s, measured)
                if e.sender.is_none() && e.verb.as_deref().is_some_and(|v| OWN_READS.contains(&v)) {
                    return;
                }
                self.last_ps = None;
                // The kernel publishes one event per dispatch. Both ends moved, so
                // both ends' rows are stale — and a create/delete verb means the
                // tree itself changed.
                for id in [e.sender.as_ref(), e.target.as_ref()].into_iter().flatten() {
                    self.last_rows.remove(id);
                }
                if matches!(
                    e.verb.as_deref(),
                    Some("create_agent") | Some("delete_agent") | Some("update_agent")
                ) {
                    self.last_tree = None;
                    if let Some(t) = &e.target {
                        self.reflect_asked.remove(t);
                    }
                }
                self.reflow();
            }
            // The kernel's own row tail said so. This is the ONE trigger that is
            // a fact rather than a guess: clearing the stamp makes the next
            // cadence pass re-read that agent immediately.
            LinkEv::RowsMoved { agent } => {
                self.last_rows.remove(&agent);
                self.last_ps = None;
            }
            // what runs moved, and what the agent's view read before the end may be old: a
            // chat's `done` comes while it still works
            LinkEv::ForkEnded { agent } => {
                self.last_ps = None;
                let mut out = Vec::new();
                if let Some(p) = self.panels.get_mut(&agent) {
                    p.on_work_ended(&mut out);
                }
                self.out.extend(out);
            }
            LinkEv::AgentEvent { agent, payload }
                if payload.get("type").and_then(Value::as_str)
                    == Some(fantastic_kernels::follow::TREE_CHANGED)
                    && crate::ui::left::kernels::id(self).as_ref() == Some(&agent) =>
            {
                self.reflect_asked.remove(&agent);
            }
            LinkEv::AgentEvent { agent, payload } => {
                // a question to the person opened or closed (#1260), the page's answer included
                self.asks_due |= matches!(
                    payload.get("type").and_then(Value::as_str),
                    Some(fantastic_ai::asked::OPENED | fantastic_ai::asked::CLOSED)
                );
                // STREAMING IS FOR THE HUMAN (owner, 2026-10-04): an AI's parts are
                // drawn only when they answer THIS client; a message between
                // agents is read whole, as its row.
                if is_part(&payload)
                    && payload.get("client_id").and_then(Value::as_str)
                        != Some(self.cfg.client_id.as_str())
                {
                    return;
                }
                if let Some(mut p) = self.panels.remove(&agent) {
                    let mut out = Vec::new();
                    let dirty = p.on_event(&payload, &mut out);
                    self.panels.insert(agent.clone(), p);
                    self.out.extend(out);
                    self.dirty |= dirty;
                }
                // A token or a status means the log is moving; read it rather than
                // reconstructing the conversation from the stream.
                self.last_rows.remove(&agent);
                // a status is the agent's pass changing phase (or ending): what runs
                // moved, so the tasks are read again too — the composer's "a pass is
                // running" is a fact of `ps`, never kept from the last read
                if payload.get("type").and_then(Value::as_str) == Some("status") {
                    self.last_ps = None;
                }
            }
        }
    }

    fn on_got(&mut self, g: Got) {
        match g {
            Got::RootReflect {
                id,
                runtime,
                provider,
                guid,
            } => {
                self.root_id = id;
                self.runtime = runtime;
                self.guid = guid;
                self.provider = provider.clone();
                if provider.is_none() {
                    self.note("no store wired — rows will not survive a restart.");
                }
                self.dirty = true;
            }
            Got::Tree(t) => {
                self.tree = Some(t);
                self.prune_drafts();
                self.last_tree = Some(Instant::now());
                self.ask_renderers();
                self.reflow();
                self.sync_term();
                if let Some(w) = self.want.take() {
                    self.open_recipe(w);
                }
                // First tree: open the pane for whatever the cursor landed on, so
                // the shell is usable without a keystroke.
                if let (Some(a), k) = (self.selected().cloned(), self.selected_kind()) {
                    if !self.panels.contains_key(&a) {
                        self.select(a, k);
                    }
                }
            }
            Got::RunCell(cell) => {
                // the cell `run` made (without the canvas): the pane shows it
                self.open_term(cell);
                self.dirty = true;
            }
            Got::TermAttached {
                agent,
                job_id,
                replay,
            } => {
                // a pane closed (or moved on) before its attach came: nothing to draw
                let shown = self.named.term.as_ref() == Some(&agent);
                if shown && !self.term_open() {
                    self.select(agent.clone(), PanelKind::Terminal);
                }
                if let Some(p) = self.panels.get_mut(&agent).filter(|_| shown) {
                    if let Some(t) = p
                        .as_any_mut()
                        .downcast_mut::<crate::panel::terminal::TerminalPanel>()
                    {
                        t.attach(job_id, &replay);
                    }
                }
                self.dirty = true;
            }
            Got::Agents { records } => {
                self.records = records.into_iter().map(|r| (r.id.clone(), r)).collect();
                // a chat gone takes what its calls ran with it (#1290)
                let records = &self.records;
                self.runs.retain(|c| records.contains_key(c));
                self.ask_renderers();
                self.dirty = true;
            }
            Got::Runs {
                chat,
                on,
                job,
                seq,
                reply,
            } => {
                let moved = match job {
                    Some(id) => self.runs.job_read(&chat, seq, id, &reply),
                    None => self.runs.monitors_read(&chat, seq, &on, &reply),
                };
                if moved {
                    self.reflow();
                }
                self.dirty = true;
            }
            Got::Asked(open) => {
                self.asks_inflight = false;
                self.asks_read(&open);
            }
            Got::Renderer { agent, ratatui } => self.on_renderer(agent, ratatui),
            Got::Ps(tasks) => {
                let busy_before: HashSet<AgentId> = self
                    .tasks
                    .iter()
                    .filter(|t| crate::presence::is_work(t))
                    .map(|t| t.agent.clone())
                    .collect();
                let busy_now: HashSet<AgentId> = tasks
                    .iter()
                    .filter(|t| crate::presence::is_work(t))
                    .map(|t| t.agent.clone())
                    .collect();
                // An agent that was working and is not any more just finished.
                for a in busy_before.difference(&busy_now) {
                    self.done.insert(a.clone());
                    self.last_rows.remove(a);
                }
                for a in &busy_now {
                    self.done.remove(a);
                }
                self.tasks = tasks;
                // no stamp here either (see `Got::Rows`): an event while `ps` was out
                // cleared it, and the tasks are read again
                self.reflow();
            }
            Got::Rows {
                agent,
                rows,
                full,
                next,
            } => {
                self.rows_inflight.remove(&agent);
                // the execution rows go on from the newest id any read returned
                let c = self.row_cursor.entry(agent.clone()).or_default();
                c.exec = c.exec.max(next.exec);
                if full {
                    self.store.apply_full(&agent, rows);
                } else {
                    self.store.apply_page(&agent, rows);
                }
                // NO STAMP HERE: the read's own stamp went down when it was asked
                // (`due`). An event that came while it was out (a row the agent took
                // after the read was answered) cleared it, and the next `due` reads
                // again; stamping now would swallow that event — the answer of a pass
                // that lands after its ack would then show only on the next message.
                self.reflow();
            }
            Got::Reflect { agent, reply } => {
                self.reflects.insert(agent.clone(), reply);
                self.reflect_asked.insert(agent);
                self.dirty = true;
            }
            Got::Sent {
                target,
                reply,
                panel,
            } => {
                self.on_reply(&target, &reply, panel);
            }
            Got::Refused { what, err, panel } => self.on_refusal(what, err, panel),
        }
    }

    /// `reply` for the panel of `agent`: what its own call answered (`own`), or what the
    /// person's did. An agent's view takes a reply for the one of the call it has out, so it
    /// is given only its own; every other panel shows the person's.
    fn tell_panel(&mut self, agent: &AgentId, reply: &Value, own: bool) {
        let mut out = Vec::new();
        if let Some(p) = self.panels.get_mut(agent) {
            if own || p.kind() != PanelKind::Ratatui {
                p.on_reply(reply, &mut out);
            }
        }
        self.out.extend(out);
    }

    /// A reply to something the human sent (or, `own`, the target's pane itself). Routed to
    /// the panel that asked, which is why every panel parses its own replies.
    fn on_reply(&mut self, target: &AgentId, reply: &Value, own: bool) {
        // A refusal INSIDE a reply is still data and still belongs on screen.
        if let Some(e) = reply.get("error").and_then(Value::as_str) {
            self.note(format!("{target}: {e}"));
            self.asks_refused();
        }
        self.tell_panel(target, reply, own);
        // the act moved the kernel: the target's rows are read on, and the tasks again
        self.last_rows.remove(target);
        self.last_ps = None;
        self.ran(target);
        self.dirty = true;
    }

    /// WHAT A CHAT'S OWN CALLS RUN (#1290), from the rows its view read (its `rows` block): a
    /// change is drawn on its row, and the selected chat's list is read again where it runs.
    fn ran(&mut self, chat: &AgentId) {
        let is_chat = self.records.get(chat).is_some_and(|r| {
            r.handler_module.as_deref() == Some(fantastic_ai_core::chat_bundle::HANDLER_MODULE)
        });
        let Some(rows) = self
            .panels
            .get(chat)
            .filter(|_| is_chat)
            .and_then(|p| p.reply_to("rows"))
        else {
            return;
        };
        if self.runs.seen(chat, rows) {
            let shown = self.selected() == Some(chat);
            self.runs_due |= shown;
            self.reflow();
        }
    }

    fn on_refusal(&mut self, _what: What, err: KernelErr, panel: Option<AgentId>) {
        // The pane that asked shows the answer. A refusal IS the answer, and the
        // statusline can only hold one truncated line of it.
        if let KernelErr::Refused(r) = &err {
            if let Ok(v) = serde_json::to_value(r.as_ref()) {
                let own = panel.is_some();
                if let Some(agent) = panel.or_else(|| self.selected().cloned()) {
                    self.tell_panel(&agent, &v, own);
                }
            }
        }
        self.asks_refused();
        // The kernel's own words, verbatim: this shell never paraphrases them.
        self.note(format!("{err}"));
    }

    // ── the clock ────────────────────────────────────────────────────────

    pub fn on_tick(&mut self) {
        // The composer's caret blinks and presence can change with nothing
        // arriving, so a tick is always a redraw.
        self.dirty = true;
        let due = self.due();
        self.out.extend(due);
    }

    /// WHAT TO FETCH NOW. The hot set is the root, the selection, anything with a
    /// backlog, and anything with real work in flight. The root is always hot
    /// because SETTLE ROWS LIVE THERE — an agent's own log never records that its
    /// call finished.
    fn due(&mut self) -> Vec<Cmd> {
        if self.link != Link::Up {
            return Vec::new();
        }
        let now = Instant::now();
        let mut cmds = Vec::new();
        // `R`: everything is read again, whole
        let full = std::mem::take(&mut self.stale);
        if full {
            self.last_rows.clear();
            self.last_ps = None;
            self.runs_due = true;
            self.last_tree = None;
        }

        let mut hot: Vec<AgentId> = Vec::new();
        if !self.root_id.is_empty() {
            hot.push(self.root_id.clone());
        }
        match self.selected().cloned() {
            // Other pages that are not agents read nothing of their own.
            Some(a) if a.starts_with('#') => {}
            Some(a) => hot.push(a),
            None => {}
        }
        for t in &self.tasks {
            if crate::presence::is_work(t) {
                hot.push(t.agent.clone());
            }
        }
        hot.sort();
        hot.dedup();

        for a in hot {
            // A panel that keeps no conversation is not polled for rows. A terminal
            // and a file surface are streams and listings, not logs.
            let wants_rows = self.panels.get(&a).map(|p| p.needs().rows).unwrap_or(true);
            if !wants_rows && Some(&a) != self.selected() {
                continue;
            }
            // EVENT-DRIVEN (owner 2026-10-08: no idle loops): an agent's rows are
            // read when its stamp is gone — never read yet, or an event said they
            // moved (`on_link`) — never on elapsed time
            if !self.rows_inflight.contains(&a) && !self.last_rows.contains_key(&a) {
                self.rows_inflight.insert(a.clone());
                cmds.push(Cmd::Rows {
                    agent: a.clone(),
                    full,
                    after: if full {
                        None
                    } else {
                        self.row_cursor.get(&a).copied()
                    },
                });
                // Reserve the slot so a slow page does not queue a second read.
                self.last_rows.insert(a.clone(), now);
            }
            if !self.reflect_asked.contains(&a) {
                self.reflect_asked.insert(a.clone());
                cmds.push(Cmd::Reflect { agent: a.clone() });
            }
        }

        // the kernel list the left pane draws: read once, and again when it says a kernel came
        // or went (`on_link`)
        if let Some(k) = crate::ui::left::kernels::id(self) {
            if self.reflect_asked.insert(k.clone()) {
                cmds.push(Cmd::Reflect { agent: k });
            }
        }

        // the tasks and the tree, likewise: read when an event cleared them
        if self.last_ps.is_none() {
            self.last_ps = Some(now);
            cmds.push(Cmd::Ps);
        }
        // what the selected chat's own calls run (#1290): read where it runs when it is selected,
        // and again when its rows changed what it runs; only while its open view shows the list
        let sel = self.selected().cloned();
        if std::mem::take(&mut self.runs_due) || sel != self.runs_of {
            if let Some(chat) = sel.as_ref().filter(|c| self.panels.contains_key(*c)) {
                let (seq, reads) = self.runs.reads(chat);
                for (on, job) in reads {
                    let chat = chat.clone();
                    cmds.push(Cmd::Runs { chat, on, job, seq });
                }
            }
            self.runs_of = sel;
        }
        // the open questions (#1260): when a chat said so, and with the tree (a chat gone takes
        // its questions with it)
        self.asks_due |= self.last_tree.is_none();
        if self.asks_due && !self.asks_inflight {
            self.asks_due = false;
            self.asks_inflight = true;
            cmds.push(Cmd::Asked);
        }
        if self.last_tree.is_none() {
            self.last_tree = Some(now);
            cmds.push(Cmd::Tree);
            cmds.push(Cmd::Agents);
        }

        // One watch for the selection, and one only: a watch frame carries no
        // source id, so a socket is per agent and the cap is real.
        if let Some(a) = self.selected().cloned() {
            let wants = self
                .panels
                .get(&a)
                .map(|p| p.needs().watch)
                .unwrap_or(false);
            if wants && self.watched.insert(a.clone()) {
                cmds.push(Cmd::Watch(a));
            }
        }

        cmds
    }

    /// Queue what the last events made due (`due`).
    pub fn pump(&mut self) {
        let due = self.due();
        self.out.extend(due);
    }

    /// Send whatever is in the composer: a message or a verb call to the selected agent. It
    /// answers no question (#1260): that is done at the question.
    pub fn submit(&mut self) {
        if self.composer.mode == Mode::Locked {
            self.note("acts are unavailable in this kernel — see the note above.");
            return;
        }
        self.composer_follows();
        let Some(target) = self.selected().cloned().filter(|a| !a.starts_with('#')) else {
            self.note("select an agent first.");
            return;
        };
        let verb = self.composer.is_verb();
        let Some(line) = self.composer.take() else {
            return;
        };

        if verb {
            match Composer::parse_verb(&line) {
                Ok(payload) => self.out.push(Cmd::Send {
                    target,
                    payload,
                    panel: false,
                }),
                Err(e) => self.note(format!("not a verb call: {e}")),
            }
            return;
        }
        let text = Composer::payload_text(&line).to_string();
        self.say(&target, &text, None);
    }

    /// The person's message to `target`; `re`: the question it answers.
    pub(crate) fn say(&mut self, target: &AgentId, text: &str, re: Option<RowId>) {
        let payload = say_payload(target, text, &self.cfg.client_id, re);
        self.out.push(Cmd::Send {
            target: target.clone(),
            payload,
            panel: false,
        });
    }
}

/// The payload a human's message becomes. `re` is what threads an answer onto the row that
/// asked, and it is the ONLY mechanism: there is no answer verb, because nothing was ever
/// parked waiting for one.
fn say_payload(to: &AgentId, text: &str, client_id: &str, re: Option<RowId>) -> Value {
    let mut p = json!({
        "type": "send",
        "text": text,
        "client_id": client_id,
        "to": [to],
    });
    if let Some(r) = re {
        p["re"] = json!(r);
    }
    p
}

/// The ids from the root down to `id`'s parent.
fn ancestors(t: &TreeNode, id: &str) -> Vec<AgentId> {
    fn go(n: &TreeNode, id: &str, path: &mut Vec<AgentId>) -> bool {
        if n.id == id {
            return true;
        }
        path.push(n.id.clone());
        if n.children.iter().any(|c| go(c, id, path)) {
            return true;
        }
        path.pop();
        false
    }
    let mut path = Vec::new();
    go(t, id, &mut path);
    path
}

/// Whether an agent event is a streamed part (`part_start` / `_delta` / `_end` /
/// `_abort`).
fn is_part(payload: &Value) -> bool {
    payload
        .get("type")
        .and_then(Value::as_str)
        .is_some_and(|t| t.starts_with("part_"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use fantastic_host::model::TreeNode;

    fn app_on(id: &str) -> App {
        let leaf = |id: &str| TreeNode {
            id: id.into(),
            parent_id: None,
            handler_module: Some("x.tools".into()),
            display_name: None,
            description: None,
            children: vec![],
        };
        let mut app = App::new();
        app.screen = ratatui::layout::Rect::new(0, 0, 120, 40);
        app.tree = Some(TreeNode {
            children: vec![leaf(id)],
            ..leaf("root")
        });
        app.reflow();
        app.sel = app
            .trows
            .iter()
            .position(|r| r.id.as_str() == id)
            .expect("the row");
        app
    }

    /// #1251 step 3: the line typed for one agent stays with it while another is selected,
    /// comes back on the way back, and the other agent starts from its own (empty) line.
    #[test]
    fn each_agents_unsent_line_survives_a_switch_away_and_back() {
        let leaf = |id: &str| TreeNode {
            id: id.into(),
            parent_id: None,
            handler_module: Some("x.tools".into()),
            display_name: None,
            description: None,
            children: vec![],
        };
        let mut app = App::new();
        app.tree = Some(TreeNode {
            children: ["a", "b"].map(leaf).to_vec(),
            ..leaf("root")
        });
        app.reflow();
        let at = |app: &App, id: &str| {
            app.trows
                .iter()
                .position(|r| r.id.as_str() == id)
                .expect("the row")
        };
        app.sel = at(&app, "a");
        app.composer_follows();
        app.composer.insert_str("half a thought");
        app.sel = at(&app, "b");
        app.composer_follows();
        assert_eq!(app.composer.text, "", "b starts from its own line");
        app.composer.insert_str("for b");
        app.sel = at(&app, "a");
        app.composer_follows();
        assert_eq!(
            (app.composer.text.as_str(), app.composer.mode),
            ("half a thought", Mode::Message)
        );
        assert_eq!(app.composer.caret, "half a thought".len());
        app.sel = at(&app, "b");
        app.composer_follows();
        assert_eq!(app.composer.text, "for b");
        // a send takes the line of the agent it goes to; the one left behind is not sent
        app.submit();
        assert_eq!(app.composer.text, "");
        app.sel = at(&app, "a");
        app.composer_follows();
        assert_eq!(app.composer.text, "half a thought");
        // an agent gone from the tree takes its held line with it
        app.composer.insert_str(" more");
        app.sel = at(&app, "b");
        app.composer_follows();
        assert!(app.drafts.contains_key(&AgentId::from("a")));
        app.on_got(Got::Tree(TreeNode {
            children: ["b"].map(leaf).to_vec(),
            ..leaf("root")
        }));
        assert!(app.drafts.is_empty(), "a's line went with a");
    }

    #[test]
    fn a_filter_that_hides_the_selection_lands_on_the_exact_match_not_the_old_index() {
        let leaf = |id: &str| TreeNode {
            id: id.into(),
            parent_id: None,
            handler_module: Some("x.tools".into()),
            display_name: None,
            description: None,
            children: vec![],
        };
        let mut app = App::new();
        app.screen = ratatui::layout::Rect::new(0, 0, 120, 40);
        let kids = ["a", "b", "c", "d", "ai_c", "ai_c_provider"]
            .map(leaf)
            .to_vec();
        app.tree = Some(TreeNode {
            children: kids,
            ..leaf("root")
        });
        app.reflow();
        app.sel = app
            .trows
            .iter()
            .position(|r| r.id.as_str() == "d")
            .expect("the row");
        app.filter = Some("ai_c".into());
        app.reflow();
        let ids: Vec<&str> = app.trows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["ai_c", "ai_c_provider"]);
        assert_eq!(app.selected().map(String::as_str), Some("ai_c"));
        // no exact id among the matches: the first row
        app.filter = None;
        app.reflow();
        app.sel = app
            .trows
            .iter()
            .position(|r| r.id.as_str() == "d")
            .expect("the row");
        app.filter = Some("ai_".into());
        app.reflow();
        assert_eq!(app.selected().map(String::as_str), Some("ai_c"));
    }

    fn record(id: &str, view: Value) -> Record {
        serde_json::from_value(
            serde_json::json!({"id": id, "handler_module": "x.tools", "view": view}),
        )
        .expect("a record")
    }

    const VIEW: &str = r#"{"layout": {"direction": "Vertical", "constraints": [{"Fill": 1}]},
        "blocks": [{"id": "s", "widget": "table", "title": "S", "read": {"verb": "status"}, "fields": [{"label": "state", "path": "state"}]}]}"#;

    fn renderer(app: &mut App, agent: &str, view: Option<&str>) {
        app.on_got(Got::Renderer {
            agent: agent.into(),
            ratatui: view.map(str::to_string),
        });
    }

    #[test]
    fn the_tree_and_a_changed_record_view_ask_the_kernel_for_the_agents_view() {
        let mut app = app_on("worker");
        let asked = |app: &App| {
            app.out
                .iter()
                .filter(|c| matches!(c, Cmd::Renderer { agent } if agent == "worker"))
                .count()
        };
        app.out.clear();
        app.ask_renderers();
        assert_eq!(asked(&app), 1);
        app.ask_renderers();
        assert_eq!(
            asked(&app),
            1,
            "an agent is asked once while it stays what it was"
        );
        app.on_got(Got::Agents {
            records: vec![record("worker", serde_json::json!({"ratatui": {}}))],
        });
        assert_eq!(asked(&app), 2, "a record whose view changed is asked again");
    }

    /// The person's own message, and any other agent's refusal, may land while the view's
    /// read is out: neither is taken for that read's reply.
    #[test]
    fn a_view_takes_only_the_replies_of_its_own_reads() {
        let mut app = app_on("worker");
        renderer(&mut app, "worker", Some(VIEW));
        app.select("worker".into(), PanelKind::Ratatui);
        let refused = || {
            KernelErr::Refused(Box::new(
                serde_json::from_value(serde_json::json!({"error": "not_allowed"})).unwrap(),
            ))
        };
        let held = |app: &App| app.panels["worker"].reply_to("status").cloned();
        app.on_got(Got::Sent {
            target: "worker".into(),
            reply: serde_json::json!({"accepted": true}),
            panel: false,
        });
        app.on_got(Got::Refused {
            what: What::Send,
            err: refused(),
            panel: None,
        });
        assert_eq!(held(&app), None);
        let state = serde_json::json!({"state": "idle"});
        app.on_got(Got::Sent {
            target: "worker".into(),
            reply: state.clone(),
            panel: true,
        });
        assert_eq!(held(&app), Some(state));
        // its own refused read ends that read, whichever agent is selected
        app.out.clear();
        app.select("worker".into(), PanelKind::Ratatui);
        app.sel = 0;
        app.on_got(Got::Refused {
            what: What::Send,
            err: refused(),
            panel: Some("worker".into()),
        });
        app.out.clear();
        app.select("worker".into(), PanelKind::Ratatui);
        assert!(
            app.out.iter().any(|c| matches!(c, Cmd::Send { .. })),
            "the next read goes out"
        );
    }

    #[test]
    fn an_agent_that_ships_a_view_gets_the_ratatui_panel_when_selected() {
        let mut app = app_on("worker");
        assert_eq!(app.selected_kind(), PanelKind::Generic);
        renderer(&mut app, "worker", Some(VIEW));
        assert_eq!(app.selected_kind(), PanelKind::Ratatui);
        let k = app.selected_kind();
        app.select("worker".into(), k);
        assert_eq!(app.panels["worker"].kind(), PanelKind::Ratatui);
        assert!(
            app.out
                .iter()
                .any(|c| matches!(c, Cmd::Send { target, payload, .. }
                if target == "worker" && payload["type"] == "status")),
            "{:?}",
            app.out.len()
        );
        // a new view reaches the open panel at once
        app.out.clear();
        renderer(&mut app, "worker", Some(&VIEW.replace("status", "other")));
        // the `status` read is still out: its reply is dropped, then the new view's read goes
        assert!(!app.out.iter().any(|c| matches!(c, Cmd::Send { .. })));
        let mut out = Vec::new();
        assert!(app
            .panels
            .get_mut("worker")
            .unwrap()
            .on_reply(&serde_json::json!({}), &mut out));
        assert!(out
            .iter()
            .any(|c| matches!(c, Cmd::Send { payload, .. } if payload["type"] == "other")));
        // the agent ships none any more: the generic panel
        renderer(&mut app, "worker", None);
        assert_eq!(app.selected_kind(), PanelKind::Generic);
        assert_eq!(app.panels["worker"].kind(), PanelKind::Generic);
    }

    #[test]
    fn a_generic_panel_opened_before_the_view_arrived_is_replaced() {
        let mut app = app_on("worker");
        app.select("worker".into(), PanelKind::Generic);
        assert_eq!(app.panels["worker"].kind(), PanelKind::Generic);
        renderer(&mut app, "worker", Some(VIEW));
        assert_eq!(app.panels["worker"].kind(), PanelKind::Ratatui);
    }

    #[test]
    fn a_view_that_does_not_parse_still_gets_the_ratatui_panel_to_draw_its_refusal() {
        let mut app = app_on("worker");
        renderer(&mut app, "worker", Some(r#"{"blocks": 3}"#));
        assert_eq!(app.selected_kind(), PanelKind::Ratatui);
        assert!(!app.out.iter().any(|c| matches!(c, Cmd::Subscribe { .. })));
    }

    #[test]
    fn a_view_that_subscribes_is_sent_its_call_once() {
        let mut app = app_on("worker");
        let sub = r#"{"layout": {"direction": "Vertical", "constraints": [{"Fill": 1}]},
            "blocks": [{"id": "s", "widget": "list", "read": {"verb": "rows"}, "items": "rows", "item": [{"path": "role"}]}],
            "subscribe": {"verb": "watch", "args": {"watcher": "$watcher"}}}"#;
        let count = |app: &App| {
            app.out.iter().filter(|c| matches!(c, Cmd::Subscribe { agent, call } if agent == "worker" && call.verb == "watch")).count()
        };
        renderer(&mut app, "worker", Some(sub));
        renderer(&mut app, "worker", Some(sub));
        assert_eq!(count(&app), 1);
        renderer(&mut app, "worker", Some(VIEW));
        renderer(&mut app, "worker", Some(sub));
        assert_eq!(
            count(&app),
            1,
            "the same call is not sent again, a watch stays"
        );
        renderer(&mut app, "worker", None);
        renderer(&mut app, "worker", Some(sub));
        assert_eq!(
            count(&app),
            2,
            "an agent that shipped no view and ships one again is sent its call again"
        );
    }

    /// #1290: a chat's jobs and monitors come from the rows its view reads (its own calls'
    /// replies); the selected chat's are read where they run, once, and again only when its
    /// rows change what it runs; a row read there that says the job ended takes it off.
    #[test]
    fn a_chats_own_calls_run_what_its_rows_say_and_the_selected_chats_are_read_where_they_run() {
        let chat = fantastic_ai_core::chat_bundle::HANDLER_MODULE;
        let mut app = app_on("lead");
        app.link = Link::Up;
        app.on_got(Got::Agents {
            records: vec![serde_json::from_value(
                serde_json::json!({"id": "lead", "handler_module": chat}),
            )
            .unwrap()],
        });
        // a view whose block reads the chat's `rows`, as the chat's own does
        let view = r#"{"layout": {"direction": "Vertical", "constraints": [{"Fill": 1}]},
            "blocks": [{"id": "rows", "widget": "list", "read": {"verb": "rows"}, "items": "rows", "item": [{"path": "content"}]}]}"#;
        renderer(&mut app, "lead", Some(view));
        app.select("lead".into(), PanelKind::Ratatui);
        let runs = |app: &mut App| {
            app.due()
                .into_iter()
                .filter_map(|c| match c {
                    Cmd::Runs { chat, on, job, seq } => Some((chat, on, job, seq)),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert!(runs(&mut app).is_empty(), "it runs nothing yet");
        // the view's `rows` read answers first (its first block): the chat's own start, and a
        // person's typed reply that is plain text
        let row = |id: i64, content: &str, source: &str| serde_json::json!({"id": id, "role": "user", "content": content, "attributes": {"source": source}});
        let mut rows = vec![
            row(
                1,
                "[reply to 5 · shell start]\n{\"job_id\":7,\"status\":\"running\",\"pty\":false}",
                "lead",
            ),
            row(
                2,
                "[reply to 1 · shell start]\n{\"job_id\":8,\"status\":\"running\"}",
                "client-1",
            ),
        ];
        app.on_got(Got::Sent {
            target: "lead".into(),
            reply: serde_json::json!({"rows": rows}),
            panel: true,
        });
        assert_eq!(app.runs.count("lead"), "1 job");
        let row_count = |app: &App| {
            app.trows
                .iter()
                .find(|r| r.id == "lead")
                .map(|r| r.runs.clone())
        };
        assert_eq!(row_count(&app).as_deref(), Some("1 job"), "on its row");
        let read = runs(&mut app);
        assert_eq!(
            read.iter()
                .map(|(c, on, job, _)| (c.as_str(), on.as_str(), *job))
                .collect::<Vec<_>>(),
            vec![("lead", "shell", Some(7))]
        );
        assert!(
            runs(&mut app).is_empty(),
            "read once until its rows change it"
        );
        let seq = read[0].3;
        // an answer to an older read is stale: nothing changes
        app.on_got(Got::Runs {
            chat: "lead".into(),
            on: "shell".into(),
            job: Some(7),
            seq: seq - 1,
            reply: serde_json::json!({"jobs": [{"job_id": 7, "status": "done"}]}),
        });
        assert_eq!(app.runs.count("lead"), "1 job", "a stale answer");
        // the job's row read where it runs says it ended (its end message never came)
        app.on_got(Got::Runs {
            chat: "lead".into(),
            on: "shell".into(),
            job: Some(7),
            seq,
            reply: serde_json::json!({"jobs": [{"job_id": 7, "status": "done"}]}),
        });
        assert_eq!(app.runs.count("lead"), "");
        assert_eq!(row_count(&app).as_deref(), Some(""));
        // the rows read again: an id that ended is never counted again
        rows.push(row(3, "ok", "lead"));
        // its view reads its rows again (as a row event makes it)
        app.select("lead".into(), PanelKind::Ratatui);
        app.on_got(Got::Sent {
            target: "lead".into(),
            reply: serde_json::json!({"rows": rows}),
            panel: true,
        });
        assert_eq!(app.runs.count("lead"), "");
        assert!(runs(&mut app).is_empty());
    }

    /// The execution rows moved are read from the newest id any read returned.
    #[test]
    fn a_row_event_rereads_from_the_newest_execution_row_read() {
        use fantastic_host::model::RowsAfter;
        let mut app = app_on("worker");
        app.link = Link::Up;
        let rows = |next| Got::Rows {
            agent: "worker".into(),
            rows: vec![],
            full: false,
            next,
        };
        app.on_got(rows(RowsAfter { exec: Some(90) }));
        app.on_got(rows(RowsAfter { exec: Some(40) }));
        app.on_link(LinkEv::RowsMoved {
            agent: "worker".into(),
        });
        let after: Vec<_> = app
            .due()
            .into_iter()
            .filter_map(|c| match c {
                Cmd::Rows {
                    agent,
                    full: false,
                    after,
                } if agent == "worker" => Some(after),
                _ => None,
            })
            .collect();
        assert_eq!(after, vec![Some(RowsAfter { exec: Some(90) })]);
    }

    /// #1328: an act's settle has the target's rows read on from the newest one read, and the
    /// tasks again.
    #[test]
    fn a_settled_act_reads_on_from_the_newest_row_and_the_tasks() {
        use fantastic_host::model::RowsAfter;
        let mut app = app_on("worker");
        app.link = Link::Up;
        let _ = app.due();
        let newest = RowsAfter { exec: Some(90) };
        app.on_got(Got::Rows {
            agent: "worker".into(),
            rows: vec![],
            full: true,
            next: newest,
        });
        app.on_got(Got::Sent {
            target: "worker".into(),
            reply: serde_json::json!({}),
            panel: false,
        });
        let due = app.due();
        assert!(due
            .iter()
            .any(|c| matches!(c, Cmd::Rows { agent, full: false, after }
            if agent == "worker" && *after == Some(newest))));
        assert!(due.iter().any(|c| matches!(c, Cmd::Ps)), "{due:?}");
    }

    /// A row event that lands while the agent's read is out is not lost: the read's
    /// answer does not stamp the agent read, so the next tick reads it again.
    #[test]
    fn a_row_event_during_a_read_has_it_read_again() {
        use fantastic_host::model::RowsAfter;
        let mut app = app_on("worker");
        app.link = Link::Up;
        let asks = |app: &mut App| {
            app.due()
                .into_iter()
                .filter(|c| matches!(c, Cmd::Rows { agent, .. } if agent == "worker"))
                .count()
        };
        assert_eq!(asks(&mut app), 1, "the first read");
        assert_eq!(asks(&mut app), 0, "one read out at a time");
        app.on_link(LinkEv::RowsMoved {
            agent: "worker".into(),
        });
        app.on_got(Got::Rows {
            agent: "worker".into(),
            rows: vec![],
            full: false,
            next: RowsAfter::default(),
        });
        assert_eq!(
            asks(&mut app),
            1,
            "the event that came while the read was out reads again"
        );
        app.on_got(Got::Rows {
            agent: "worker".into(),
            rows: vec![],
            full: false,
            next: RowsAfter::default(),
        });
        assert_eq!(asks(&mut app), 0, "nothing moved since: no read");
    }

    /// A status event (a pass changed phase, or ended) has the tasks read again, so the
    /// composer's "a pass is running" follows `ps` and is not kept from an older read.
    #[test]
    fn a_status_event_rereads_the_tasks() {
        let mut app = app_on("worker");
        app.link = Link::Up;
        let _ = app.due();
        assert!(
            !app.due().iter().any(|c| matches!(c, Cmd::Ps)),
            "nothing moved: no read"
        );
        app.on_link(LinkEv::AgentEvent {
            agent: "worker".into(),
            payload: serde_json::json!({"type": "status", "phase": "done"}),
        });
        assert!(
            app.due().iter().any(|c| matches!(c, Cmd::Ps)),
            "the tasks are read again"
        );
        // the pass ends while that read is out: its answer does not swallow the event
        app.on_link(LinkEv::AgentEvent {
            agent: "worker".into(),
            payload: serde_json::json!({"type": "status", "phase": "done"}),
        });
        app.on_got(Got::Ps(vec![]));
        assert!(
            app.due().iter().any(|c| matches!(c, Cmd::Ps)),
            "read again after the answer lands"
        );
        assert!(
            !app.due().iter().any(|c| matches!(c, Cmd::Ps)),
            "then nothing moved: no read"
        );
    }

    /// The end of an agent's own work has the tasks read again, and its view: the chat's `done`
    /// status comes before its last work ends, and no row tells that end (#1424).
    #[test]
    fn the_end_of_an_agents_work_rereads_the_tasks_and_its_view() {
        #[derive(Default)]
        struct Told(std::sync::Arc<std::sync::atomic::AtomicUsize>);
        impl Panel for Told {
            fn kind(&self) -> PanelKind {
                PanelKind::Generic
            }
            fn needs(&self) -> crate::panel::Needs {
                crate::panel::Needs {
                    rows: false,
                    watch: true,
                }
            }
            fn on_key(
                &mut self,
                _k: crossterm::event::KeyEvent,
                _cx: &crate::panel::Cx<'_>,
                _out: &mut Vec<Cmd>,
            ) -> crate::panel::Handled {
                crate::panel::Handled::No
            }
            fn on_event(&mut self, _payload: &Value, _out: &mut Vec<Cmd>) -> bool {
                false
            }
            fn on_select(&mut self, _cx: &crate::panel::Cx<'_>, _out: &mut Vec<Cmd>) {}
            fn on_work_ended(&mut self, _out: &mut Vec<Cmd>) {
                self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
            fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
                self
            }
            fn render(
                &self,
                _f: &mut ratatui::Frame<'_>,
                _area: ratatui::layout::Rect,
                _cx: &crate::panel::Cx<'_>,
            ) {
            }
        }
        let mut app = app_on("worker");
        app.link = Link::Up;
        let told = Told::default();
        let count = std::sync::Arc::clone(&told.0);
        app.panels.insert("worker".into(), Box::new(told));
        let _ = app.due();
        assert!(!app.due().iter().any(|c| matches!(c, Cmd::Ps)));
        app.on_link(LinkEv::ForkEnded {
            agent: "worker".into(),
        });
        assert!(app.due().iter().any(|c| matches!(c, Cmd::Ps)));
        assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    /// A panel with a derived state of its own per View (a scroll position), and an animation.
    #[derive(Default)]
    struct Scrolled {
        at: u16,
        moving: bool,
    }

    impl Panel for Scrolled {
        fn kind(&self) -> PanelKind {
            PanelKind::Generic
        }
        fn needs(&self) -> panel::Needs {
            panel::Needs::default()
        }
        fn on_key(
            &mut self,
            _k: crossterm::event::KeyEvent,
            _cx: &Cx<'_>,
            _out: &mut Vec<Cmd>,
        ) -> panel::Handled {
            panel::Handled::No
        }
        fn on_event(&mut self, _payload: &Value, _out: &mut Vec<Cmd>) -> bool {
            false
        }
        fn on_select(&mut self, _cx: &Cx<'_>, _out: &mut Vec<Cmd>) {}
        fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
            self
        }
        fn take_view(&mut self) -> Option<Box<dyn std::any::Any>> {
            Some(Box::new(std::mem::take(&mut self.at)))
        }
        fn put_view(&mut self, view: Box<dyn std::any::Any>) {
            self.at = *view.downcast::<u16>().expect("this panel's own state");
        }
        fn render(&self, _f: &mut ratatui::Frame<'_>, _area: ratatui::layout::Rect, _cx: &Cx<'_>) {}
        fn animating(&self) -> bool {
            self.moving
        }
    }

    fn scrolled<'a>(app: &'a mut App, id: &str) -> &'a mut Scrolled {
        app.panels
            .get_mut(id)
            .expect("the panel")
            .as_any_mut()
            .downcast_mut()
            .expect("a Scrolled")
    }

    /// Two Views of one shell: each has its own screen and its own scroll, and neither sees
    /// the other's.
    #[test]
    fn each_view_gets_its_own_screen_and_panel_state_back() {
        let big = ratatui::layout::Rect::new(0, 0, 120, 40);
        let mut app = app_on("worker");
        app.panels
            .insert("worker".into(), Box::new(Scrolled::default()));
        app.panels
            .insert("gone".into(), Box::new(Scrolled::default()));
        scrolled(&mut app, "worker").at = 7;
        scrolled(&mut app, "gone").at = 9;
        let first = app.leave();
        assert_eq!(app.screen, ratatui::layout::Rect::default());
        assert_eq!(
            scrolled(&mut app, "worker").at,
            0,
            "a new View starts fresh"
        );
        app.enter(ViewSlots::default());
        app.screen = ratatui::layout::Rect::new(0, 0, 50, 10);
        scrolled(&mut app, "worker").at = 2;
        let second = app.leave();
        // a panel that went while the View was out: its state goes with it
        app.panels.remove("gone");
        app.enter(first);
        assert_eq!((app.screen, scrolled(&mut app, "worker").at), (big, 7));
        app.leave();
        app.enter(second);
        assert_eq!((app.screen.width, scrolled(&mut app, "worker").at), (50, 2));
    }

    #[test]
    fn only_the_selected_agents_panel_animates_the_screen() {
        let mut app = app_on("worker");
        assert!(!app.animating(), "no panel yet");
        for id in ["root", "worker"] {
            app.panels.insert(id.into(), Box::new(Scrolled::default()));
        }
        scrolled(&mut app, "root").moving = true;
        assert!(!app.animating(), "another agent's panel moves unseen");
        scrolled(&mut app, "worker").moving = true;
        assert!(app.animating());
    }

    /// What `cmds` reads, in a word each: `rows <agent> <whole>`, `reflect <agent>`, `ps`…
    fn reads(cmds: Vec<Cmd>) -> Vec<String> {
        let mut out: Vec<String> = cmds
            .into_iter()
            .filter_map(|c| match c {
                Cmd::Rows { agent, full, after } => Some(format!(
                    "rows {agent} full={full} after={}",
                    after.is_some()
                )),
                Cmd::Reflect { agent } => Some(format!("reflect {agent}")),
                Cmd::Ps => Some("ps".into()),
                Cmd::Tree => Some("tree".into()),
                Cmd::Agents => Some("agents".into()),
                _ => None,
            })
            .collect();
        out.sort();
        out
    }

    /// The reads of the root and the selection go out once, only while the kernel answers;
    /// `R` (`stale`) has all of it read again, the rows whole and not from the last cursor.
    #[test]
    fn a_pump_reads_what_is_due_once_and_a_stale_app_reads_it_all_again() {
        use fantastic_host::model::RowsAfter;
        let mut app = app_on("worker");
        app.root_id = "root".into();
        app.pump();
        assert_eq!(reads(app.drain_cmds()), Vec::<String>::new(), "a link down");
        app.link = Link::Up;
        app.pump();
        assert_eq!(
            reads(app.drain_cmds()),
            [
                "agents",
                "ps",
                "reflect root",
                "reflect worker",
                "rows root full=false after=false",
                "rows worker full=false after=false",
                "tree",
            ]
        );
        for a in ["root", "worker"] {
            app.on_got(Got::Rows {
                agent: a.into(),
                rows: vec![],
                full: false,
                next: RowsAfter { exec: Some(9) },
            });
        }
        app.pump();
        assert_eq!(
            reads(app.drain_cmds()),
            Vec::<String>::new(),
            "nothing moved"
        );
        app.stale = true;
        app.pump();
        assert_eq!(
            reads(app.drain_cmds()),
            [
                "agents",
                "ps",
                "rows root full=true after=false",
                "rows worker full=true after=false",
                "tree",
            ]
        );
        assert!(!app.stale, "asked once");
    }

    #[test]
    fn a_tick_redraws_and_queues_what_is_due() {
        let mut app = app_on("worker");
        app.dirty = false;
        app.on_tick();
        assert!(app.dirty, "the caret blinks with nothing arriving");
        assert!(app.drain_cmds().is_empty(), "a link down is asked nothing");
        app.link = Link::Up;
        app.on_tick();
        assert!(reads(app.drain_cmds()).contains(&"tree".to_string()));
    }

    fn tree_of(ids: &[&str]) -> TreeNode {
        let leaf = |id: &str| TreeNode {
            id: id.into(),
            handler_module: Some("x.tools".into()),
            ..TreeNode::default()
        };
        TreeNode {
            children: ids.iter().map(|id| leaf(id)).collect(),
            ..leaf("root")
        }
    }

    /// `fantastic run`'s cell: it is asked for at the size the pane will have, gets its pane
    /// and the keyboard with the tree that holds it, draws its own job alone, and gives both
    /// up when it leaves the tree.
    #[test]
    fn the_run_cells_pane_comes_and_goes_with_its_agent() {
        use crate::panel::terminal::TerminalPanel;
        let mut app = app_on("worker");
        app.drain_cmds();
        assert!(!app.named.is_term("cell"));
        app.on_got(Got::RunCell("cell".into()));
        assert!(app.named.is_term("cell") && !app.named.is_term("worker"));
        let asked = app.drain_cmds();
        let [Cmd::OpenTerminal { agent, cols, rows }] = asked.as_slice() else {
            panic!("{asked:?}");
        };
        assert_eq!((agent.as_str(), *cols), ("cell", 120), "no left pane");
        assert!((8..40).contains(rows), "a part of the 40 rows: {rows}");
        assert!(!app.term_open(), "no agent of that id yet");

        app.on_got(Got::Tree(tree_of(&["worker", "cell"])));
        assert!(app.term_open());
        assert_eq!(app.panels["cell"].kind(), PanelKind::Terminal);
        assert_eq!(app.focus, Focus::Term, "the program has the keyboard");

        let attached = |agent: &str, replay: &str| Got::TermAttached {
            agent: agent.into(),
            job_id: 4,
            replay: replay.into(),
        };
        app.on_got(attached("cell", "ready"));
        app.on_got(attached("worker", "not here"));
        let drawn = app
            .panels
            .get_mut("cell")
            .unwrap()
            .as_any_mut()
            .downcast_mut::<TerminalPanel>()
            .unwrap()
            .text();
        assert_eq!(drawn.trim(), "ready");
        assert_ne!(
            app.panels.get("worker").map(|p| p.kind()),
            Some(PanelKind::Terminal),
            "only the pane's agent gets a terminal"
        );

        app.on_got(Got::Tree(tree_of(&["worker"])));
        assert!(!app.term_open());
        assert_eq!((app.focus, &app.named.term), (Focus::Tree, &None));
        app.on_got(attached("cell", "late"));
        assert!(
            !app.panels.contains_key("cell"),
            "a late attach opens nothing"
        );
    }

    /// The recipe named on the command line opens on the first tree; one with nothing to
    /// open says so and leaves the screen as it was.
    #[test]
    fn a_recipe_opens_its_agent_or_says_there_is_none() {
        let mut app = App::new();
        app.want = Some(crate::recipe::Recipe::Canvas);
        app.on_got(Got::Tree(tree_of(&["worker"])));
        assert_eq!(app.notes, ["Canvas: nothing to open"]);
        assert_eq!(app.focus, Focus::Tree);
        assert_eq!(app.want, None, "tried once");

        let mut app = App::new();
        app.want = Some(crate::recipe::Recipe::Canvas);
        let mut t = tree_of(&["worker", "pages"]);
        t.children[1].handler_module = Some(fantastic_host::find::WEB.into());
        app.on_got(Got::Tree(t));
        assert_eq!(app.selected().map(String::as_str), Some("pages"));
        assert_eq!(app.focus, Focus::Panel);
        assert!(app.notes.is_empty(), "{:?}", app.notes);

        // the cell of `run` is not made yet: its pane opens later, nothing is said
        let mut app = App::new();
        app.want = Some(crate::recipe::Recipe::Run);
        app.on_got(Got::Tree(tree_of(&["worker"])));
        assert!(app.notes.is_empty(), "{:?}", app.notes);
    }

    #[test]
    fn revealing_an_agent_opens_what_hides_it_and_one_not_in_the_tree_is_said() {
        let mut app = App::new();
        let mut t = tree_of(&["group"]);
        t.children[0].children = tree_of(&["inner"]).children;
        app.tree = Some(t);
        app.collapsed.insert("group".into());
        app.filter = Some("grou".into());
        app.reflow();
        assert!(app.reveal(&"inner".into()));
        assert_eq!(app.selected().map(String::as_str), Some("inner"));
        assert_eq!((app.filter.as_deref(), app.collapsed.len()), (None, 0));
        assert!(!app.reveal(&"nobody".into()));
        assert_eq!(app.notes, ["nobody is not in the tree yet."]);
        assert_eq!(app.selected().map(String::as_str), Some("inner"));
    }

    /// A refusal is the answer: inside a settled reply or instead of one, it is in the notes
    /// in the kernel's words and on the pane of the agent that was asked.
    #[test]
    fn a_refused_act_is_said_and_shown_on_the_pane_it_was_sent_from() {
        use crate::panel::generic::GenericPanel;
        let mut app = app_on("worker");
        app.select("worker".into(), PanelKind::Generic);
        let last = |app: &mut App| {
            app.panels
                .get_mut("worker")
                .unwrap()
                .as_any_mut()
                .downcast_mut::<GenericPanel>()
                .unwrap()
                .last
                .take()
        };
        let reply = json!({"error": "no such file", "reason": "not_found"});
        app.on_got(Got::Sent {
            target: "worker".into(),
            reply: reply.clone(),
            panel: false,
        });
        assert_eq!(app.notes, ["worker: no such file"]);
        assert_eq!(last(&mut app), Some(reply));

        app.on_got(Got::Refused {
            what: What::Send,
            err: KernelErr::Refused(Box::new(
                serde_json::from_value(json!({"error": "not_allowed"})).unwrap(),
            )),
            panel: None,
        });
        assert_eq!(app.notes.len(), 2);
        assert!(app.notes[1].contains("not_allowed"), "{:?}", app.notes);
        assert_eq!(last(&mut app).unwrap()["error"], "not_allowed");

        // no refusal of the kernel's: nothing to draw on a pane, the note says it
        app.on_got(Got::Refused {
            what: What::Tree,
            err: KernelErr::Boot("no kernel".into()),
            panel: None,
        });
        assert_eq!(app.notes[2], "no kernel");
        assert_eq!(last(&mut app), None);
    }

    /// What cannot be sent is not sent, says why, and (but for a verb line, kept in the
    /// history) stays in the composer.
    #[test]
    fn a_line_that_cannot_be_sent_says_why_and_sends_nothing() {
        let sent = |app: &mut App| {
            app.drain_cmds()
                .iter()
                .filter(|c| matches!(c, Cmd::Send { .. }))
                .count()
        };
        let mut app = App::new();
        app.composer.insert_str("hello");
        app.submit();
        assert_eq!(app.notes, ["select an agent first."]);
        assert_eq!(sent(&mut app), 0);
        assert_eq!(app.composer.text, "hello");

        let mut app = app_on("worker");
        app.composer.insert_str("/read notes.md");
        app.submit();
        assert_eq!(
            app.notes,
            ["not a verb call: \"notes.md\" is not key=value"]
        );
        assert_eq!(sent(&mut app), 0);
        assert_eq!(
            app.composer.history,
            ["/read notes.md"],
            "Up brings it back"
        );

        let mut app = app_on("worker");
        app.composer.insert_str("hello");
        app.composer.mode = Mode::Locked;
        app.submit();
        assert!(app.notes[0].starts_with("acts are unavailable"));
        assert_eq!(sent(&mut app), 0);
        assert_eq!(app.composer.text, "hello");
    }

    #[test]
    fn a_note_said_twice_in_a_row_is_kept_once_and_no_other_is_dropped() {
        let mut app = App::new();
        app.dirty = false;
        for n in ["a", "a", "b", "a"] {
            app.note(n);
        }
        assert_eq!(app.notes, ["a", "b", "a"]);
        assert!(app.dirty);
    }

    #[test]
    fn a_kernel_with_no_store_is_said_out_loud() {
        for (provider, said) in [(Some("store"), 0), (None, 1)] {
            let mut app = App::new();
            app.on_got(Got::RootReflect {
                id: "root".into(),
                runtime: "rust".into(),
                provider: provider.map(Into::into),
                guid: Some("g1".into()),
            });
            assert_eq!(
                (app.root_id.as_str(), app.guid.as_deref()),
                ("root", Some("g1"))
            );
            assert_eq!(app.provider.as_deref(), provider);
            assert_eq!(app.notes.len(), said, "{:?}", app.notes);
        }
    }
}
