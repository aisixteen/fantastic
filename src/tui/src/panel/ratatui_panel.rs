//! THE RATATUI PANEL: an agent that ships a ratatui view (`fantastic-ratatui`) draws
//! itself here. The view comes from the kernel's `renderer` reply (the bundle's own, or
//! the record's `view.ratatui`); this panel performs the reads the view names, keeps the
//! latest reply of each block and the event text each `append` block was given, and draws
//! them with the crate's `draw`.
//!
//! Reads only go to the agent's OWN verbs, one at a time (a reply is the answer of the
//! call sent before it). A block is read again on show, on `r`, and on the events the
//! view's `on` maps; there is no timer. A view that does not parse draws its refusal; a
//! refused read shows the kernel's words on the last line of the pane.

use std::cell::RefCell;
use std::collections::VecDeque;

use crossterm::event::{KeyCode as K, KeyEvent, KeyModifiers};
use fantastic_ratatui::{
    draw, draw_refusal, fill_client, fill_row, text_at, value_at, Call, RatatuiBlock, RatatuiView,
    Replies, ViewState, Widget,
};
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::widgets::Paragraph;
use ratatui::Frame;
use serde_json::{Map, Value};

use crate::asks::{Chat, Placed};
use crate::ev::Cmd;
use crate::panel::{Cx, Handled, Needs, Panel, PanelKind};
use fantastic_host::model::{AgentId, RowId};

/// Where a reply goes when it comes back.
#[derive(Debug, Clone, PartialEq)]
enum Dest {
    /// Into the reply slot of this block.
    Block(String),
    /// Nowhere: every block is read again.
    Reread,
    /// Nowhere: the call was out when the view or the reads were reset, its reply is dropped.
    Discard,
}

/// One call sent, or waiting to be sent, and where its reply goes.
#[derive(Debug, Clone, PartialEq)]
struct Req {
    payload: Value,
    dest: Dest,
}

pub struct RatatuiPanel {
    agent: AgentId,
    /// This shell's client id: what a `$client` argument of an input becomes.
    client: String,
    /// The agent's view: `None` until the kernel answered, `Err` when it does not parse.
    view: Option<Result<RatatuiView, String>>,
    replies: Replies,
    /// The chat's `rows` as it gave them and the questions in them (#1260), with the block they
    /// are drawn in; [`RatatuiPanel::replies`] holds what is drawn.
    placed: Option<(String, Placed)>,
    asks: Chat,
    /// The question to scroll to, once the rows hold it.
    go: Option<RowId>,
    /// Drawing moves the tables' offsets, so the draw (`&self`) borrows it.
    state: RefCell<ViewState>,
    queue: VecDeque<Req>,
    inflight: Option<Req>,
    /// The kernel's words of the last refused read.
    refusal: Option<String>,
    /// Esc left the focused input: it takes no keys until the focus moves.
    muted: bool,
}

impl RatatuiPanel {
    pub fn new(agent: AgentId, client: &str) -> Self {
        Self {
            agent,
            client: client.to_string(),
            view: None,
            replies: Replies::new(),
            placed: None,
            asks: Chat::default(),
            go: None,
            state: RefCell::new(ViewState::default()),
            queue: VecDeque::new(),
            inflight: None,
            refusal: None,
            muted: false,
        }
    }

    /// Take the agent's view (the parse of the kernel's answer). A view that differs from
    /// the one held replaces it and every block is read again.
    pub fn set_view(&mut self, view: Result<RatatuiView, String>, out: &mut Vec<Cmd>) {
        if self.view.as_ref() == Some(&view) {
            return;
        }
        if let Ok(v) = &view {
            self.replies.retain(|id, _| v.block(id).is_some());
            self.placed.take_if(|(id, _)| v.block(id).is_none());
        }
        self.view = Some(view);
        *self.state.borrow_mut() = ViewState::default();
        self.muted = false;
        // what was out was asked of the old view
        self.forget();
        self.ask_all(out);
    }

    /// The chat's questions as they are now: their items are written again.
    pub fn set_asks(&mut self, asks: Chat) {
        if self.asks != asks {
            self.asks = asks;
            self.fill_asks();
        }
    }

    /// Scroll to question `re`, now or once the rows that hold it are read.
    pub fn go_to(&mut self, re: RowId) {
        self.go = Some(re);
        self.fill_asks();
    }

    fn fill_asks(&mut self) {
        let Some((id, placed)) = &self.placed else {
            return;
        };
        let Some(shown) = self.replies.get_mut(id) else {
            return;
        };
        placed.fill(shown, &self.asks);
        if let Some(at) = self.go.and_then(|re| placed.item(re)) {
            let len = shown["rows"].as_array().map_or(0, Vec::len);
            self.state.borrow_mut().select(id, at, len);
            self.go = None;
        }
    }

    /// The view, when there is one that parsed.
    fn parsed(&self) -> Option<&RatatuiView> {
        self.view.as_ref().and_then(|v| v.as_ref().ok())
    }

    /// Block `id` draws the agent's `rows`.
    fn reads_rows(&self, id: &str) -> bool {
        let read = self.parsed().and_then(|v| v.block(id)?.read.as_ref());
        read.is_some_and(|r| r.verb == "rows")
    }

    /// Queue the read of block `id` (once), when it has one. `moved`: what it reads changed just
    /// now, so one that is out already may have been answered before that and is no reason to
    /// leave it.
    fn want(&mut self, id: &str, moved: bool) {
        let Some(read) = self
            .parsed()
            .and_then(|v| v.block(id))
            .and_then(|b| b.read.clone())
        else {
            return;
        };
        let req = Req {
            payload: read.payload(None),
            dest: Dest::Block(id.to_string()),
        };
        let out = !moved && self.inflight.as_ref() == Some(&req);
        if !out && !self.queue.contains(&req) {
            self.queue.push_back(req);
        }
    }

    fn want_all(&mut self, moved: bool) {
        let ids: Vec<String> = self
            .parsed()
            .map(|v| v.blocks.iter().map(|b| b.id.clone()).collect())
            .unwrap_or_default();
        for id in ids {
            self.want(&id, moved);
        }
    }

    /// Send the next call when none is out.
    fn pump(&mut self, out: &mut Vec<Cmd>) {
        if self.inflight.is_some() {
            return;
        }
        if let Some(req) = self.queue.pop_front() {
            out.push(Cmd::Send {
                target: self.agent.clone(),
                payload: req.payload.clone(),
                panel: true,
            });
            self.inflight = Some(req);
        }
    }

    fn ask_all(&mut self, out: &mut Vec<Cmd>) {
        self.want_all(false);
        self.pump(out);
    }

    /// Drop what waits to be sent; a call already out stays (its reply comes, and answers
    /// that call) and its reply is discarded.
    fn forget(&mut self) {
        self.queue.clear();
        if let Some(req) = self.inflight.as_mut() {
            req.dest = Dest::Discard;
        }
    }

    /// `r`: forget what is out and read every block again.
    fn reread(&mut self, out: &mut Vec<Cmd>) {
        self.forget();
        self.refusal = None;
        self.ask_all(out);
    }

    fn focused(&self) -> Option<&RatatuiBlock> {
        let v = self.parsed()?;
        v.blocks.get(self.state.borrow().focus)
    }

    /// The focused block holds a text field that takes keys.
    fn typing(&self) -> bool {
        !self.muted && self.focused().is_some_and(|b| b.input.is_some())
    }

    /// How many rows the table or list `b` holds now.
    fn len_of(&self, b: &RatatuiBlock) -> usize {
        let Some(path) = b.rows.as_deref().or(b.items.as_deref()) else {
            return 0;
        };
        self.replies
            .get(&b.id)
            .and_then(|r| value_at(r, path))
            .and_then(Value::as_array)
            .map_or(0, Vec::len)
    }

    /// Enter: the input's call with the typed text, or the table's / list's call on the
    /// selected row.
    fn enter(&mut self, out: &mut Vec<Cmd>) {
        let Some(b) = self.focused().cloned() else {
            return;
        };
        let req = if let Some(input) = &b.input {
            let text = self.state.borrow().input_text(&b.id).trim().to_string();
            if text.is_empty() {
                return;
            }
            let mut args = match fill_client(&Value::Object(input.args.clone()), &self.client) {
                Value::Object(m) => m,
                _ => Map::new(),
            };
            args.insert(input.arg.clone(), Value::from(text));
            self.state.borrow_mut().set_input(&b.id, "");
            Req {
                payload: Call {
                    verb: input.verb.clone(),
                    args,
                }
                .payload(None),
                dest: input.into.clone().map_or(Dest::Reread, Dest::Block),
            }
        } else if let Some(e) = &b.enter {
            let row = {
                let st = self.state.borrow();
                st.selected_row(&b, &self.replies).cloned()
            };
            let Some(row) = row else {
                return;
            };
            let args = match fill_row(&Value::Object(e.args.clone()), &row) {
                Value::Object(m) => m,
                _ => Map::new(),
            };
            Req {
                payload: Call {
                    verb: e.verb.clone(),
                    args,
                }
                .payload(None),
                dest: e.into.clone().map_or(Dest::Reread, Dest::Block),
            }
        } else {
            return;
        };
        self.queue.push_back(req);
        self.pump(out);
    }

    /// Move the focus one block; false at the edge (the shell's own ring goes on from there).
    pub fn tab(&mut self, forward: bool) -> bool {
        let n = self.parsed().map_or(0, |v| v.blocks.len());
        let mut st = self.state.borrow_mut();
        let at = st.focus;
        let to = if forward { at + 1 } else { at.wrapping_sub(1) };
        if to >= n {
            return false;
        }
        st.focus = to;
        drop(st);
        self.muted = false;
        true
    }

    fn typed(&mut self, f: impl FnOnce(&mut String)) {
        let Some(id) = self.focused().map(|b| b.id.clone()) else {
            return;
        };
        let mut text = self.state.borrow().input_text(&id).to_string();
        f(&mut text);
        self.state.borrow_mut().set_input(&id, &text);
    }

    #[cfg(test)]
    pub fn focus(&self) -> usize {
        self.state.borrow().focus
    }
}

impl Panel for RatatuiPanel {
    fn kind(&self) -> PanelKind {
        PanelKind::Ratatui
    }

    fn needs(&self) -> Needs {
        Needs {
            rows: false,
            watch: true,
        }
    }

    fn on_key(&mut self, k: KeyEvent, _cx: &Cx<'_>, out: &mut Vec<Cmd>) -> Handled {
        if self.parsed().is_none() {
            return Handled::No;
        }
        if k.code == K::Tab || k.code == K::BackTab {
            return if self.tab(k.code == K::Tab) {
                Handled::Yes
            } else {
                Handled::No
            };
        }
        if self.typing() {
            if k.modifiers.contains(KeyModifiers::CONTROL) {
                return Handled::No;
            }
            match k.code {
                K::Esc => self.muted = true,
                K::Enter => self.enter(out),
                K::Backspace => self.typed(|t| {
                    t.pop();
                }),
                K::Char(c) => self.typed(|t| t.push(c)),
                _ => return Handled::No,
            }
            return Handled::Yes;
        }
        let Some(b) = self.focused().cloned() else {
            return Handled::No;
        };
        let rows = self.len_of(&b);
        let moves = matches!(b.widget, Widget::Table | Widget::List) && rows > 0;
        match k.code {
            K::Char('r') => self.reread(out),
            K::Down | K::Char('j') if moves => {
                self.state.borrow_mut().move_selection(&b.id, 1, rows)
            }
            K::Up | K::Char('k') if moves => {
                self.state.borrow_mut().move_selection(&b.id, -1, rows)
            }
            K::PageDown if moves => self.state.borrow_mut().move_selection(&b.id, 10, rows),
            K::PageUp if moves => self.state.borrow_mut().move_selection(&b.id, -10, rows),
            // back to the end, following new rows again (#1242)
            K::End if moves => self
                .state
                .borrow_mut()
                .move_selection(&b.id, isize::MAX, rows),
            K::Enter => self.enter(out),
            _ => return Handled::No,
        }
        Handled::Yes
    }

    fn on_event(&mut self, event: &Value, out: &mut Vec<Cmd>) -> bool {
        let Some(v) = self.parsed() else {
            return false;
        };
        let ty = event.get("type").and_then(Value::as_str);
        // A COPY OF A CALL to one of the view's reads (this pane's own, another view's) is no
        // event, though a watcher gets it too: a read moves nothing. An event of the same type
        // names the agent it comes from.
        let reads = |b: &RatatuiBlock| b.read.as_ref().is_some_and(|r| ty == Some(r.verb.as_str()));
        if event.get("source").is_none() && v.blocks.iter().any(reads) {
            return false;
        }
        let mut ids: Vec<String> = Vec::new();
        for key in ty.into_iter().chain(["*"]) {
            for id in v.on.get(key).into_iter().flatten() {
                if !ids.contains(id) {
                    ids.push(id.clone());
                }
            }
        }
        // the blocks that append this event's text (the parse keeps them out of `ids`)
        let appends: Vec<(String, String)> = v
            .blocks
            .iter()
            .filter_map(|b| {
                b.append
                    .as_ref()
                    .filter(|a| ty == Some(a.event.as_str()))
                    .map(|a| (b.id.clone(), text_at(event, &a.path)))
            })
            .collect();
        if ids.is_empty() && appends.is_empty() {
            return false;
        }
        {
            let mut st = self.state.borrow_mut();
            // a block read again starts its appended text over
            for id in &ids {
                st.clear_appended(id);
            }
            for (id, text) in &appends {
                st.append(id, text);
            }
        }
        for id in &ids {
            self.want(id, true);
        }
        self.pump(out);
        true
    }

    fn on_select(&mut self, _cx: &Cx<'_>, out: &mut Vec<Cmd>) {
        self.ask_all(out);
    }

    fn on_work_ended(&mut self, out: &mut Vec<Cmd>) {
        self.want_all(true);
        self.pump(out);
    }

    fn on_reply(&mut self, reply: &Value, out: &mut Vec<Cmd>) -> bool {
        let Some(req) = self.inflight.take() else {
            return false;
        };
        if req.dest == Dest::Discard {
            self.pump(out);
            return true;
        }
        self.refusal = fantastic_kernel::error_text(reply).map(|e| {
            match reply.get("reason").and_then(Value::as_str) {
                Some(r) => format!("refused: {e} ({r})"),
                None => format!("refused: {e}"),
            }
        });
        match req.dest {
            // a refusal keeps what the block showed (its words are on the last line)
            Dest::Block(id) if self.refusal.is_none() => {
                if self.reads_rows(&id) {
                    let (placed, shown) = Placed::new(reply, &self.agent);
                    self.replies.insert(id.clone(), shown);
                    self.placed = Some((id, placed));
                    self.fill_asks();
                } else {
                    self.replies.insert(id, reply.clone());
                }
            }
            Dest::Block(_) => {}
            Dest::Reread => self.want_all(false),
            Dest::Discard => {}
        }
        self.pump(out);
        true
    }

    fn reply_to(&self, verb: &str) -> Option<&Value> {
        let b = self
            .parsed()?
            .blocks
            .iter()
            .find(|b| b.read.as_ref().is_some_and(|r| r.verb == verb))?;
        match &self.placed {
            Some((id, p)) if *id == b.id => Some(&p.raw),
            _ => self.replies.get(&b.id),
        }
    }

    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }

    fn text_input(&self) -> bool {
        self.typing()
    }

    fn render(&self, f: &mut Frame<'_>, area: Rect, _cx: &Cx<'_>) {
        let (body, last) = match (&self.refusal, area.height > 1) {
            (Some(_), true) => (
                Rect {
                    height: area.height - 1,
                    ..area
                },
                Some(Rect {
                    y: area.y + area.height - 1,
                    height: 1,
                    ..area
                }),
            ),
            _ => (area, None),
        };
        match &self.view {
            None => f.render_widget(Paragraph::new("reading the view…"), body),
            Some(Err(e)) => draw_refusal(e, body, f.buffer_mut()),
            Some(Ok(v)) => draw(
                v,
                &self.replies,
                &mut self.state.borrow_mut(),
                body,
                f.buffer_mut(),
            ),
        }
        if let (Some(r), Some(rect)) = (&self.refusal, last) {
            f.render_widget(
                Paragraph::new(r.clone()).style(Style::default().fg(Color::Red)),
                rect,
            );
        }
    }

    fn status(&self, _cx: &Cx<'_>) -> Option<String> {
        Some(format!(
            "{} · ratatui view · Tab block · r read again",
            self.agent
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const VIEW: &str = r#"{
      "layout": {"direction": "Vertical", "constraints": [{"Length": 6}, {"Length": 5}, {"Length": 4}]},
      "blocks": [
        {"id": "jobs", "widget": "table", "title": "Jobs", "read": {"verb": "list"}, "rows": "jobs",
         "columns": [{"label": "target", "path": "target", "width": {"Fill": 1}}],
         "enter": {"verb": "history", "args": {"job_id": "$row.id"}, "into": "last"}},
        {"id": "last", "widget": "table", "title": "Last", "read": {"verb": "history"}, "rows": "history",
         "columns": [{"label": "result", "path": "result", "width": {"Fill": 1}}]},
        {"id": "say", "widget": "paragraph", "title": "Say", "input": {"verb": "search", "arg": "query", "args": {"limit": 3}, "into": "last"}}
      ],
      "on": {"fired": ["last"], "*": ["jobs"]}
    }"#;

    fn key(c: K) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }

    fn with_cx<R>(f: impl FnOnce(&Cx<'_>) -> R) -> R {
        let store = crate::store::Store::default();
        let a: AgentId = "sched".into();
        f(&Cx {
            agent: &a,
            store: &store,
            reflect: None,
        })
    }

    fn sent(out: &[Cmd]) -> Vec<Value> {
        out.iter()
            .filter_map(|c| {
                if let Cmd::Send { payload, .. } = c {
                    Some(payload.clone())
                } else {
                    None
                }
            })
            .collect()
    }

    fn panel() -> (RatatuiPanel, Vec<Cmd>) {
        let mut p = RatatuiPanel::new("sched".into(), "me_tab");
        let mut out = Vec::new();
        p.set_view(fantastic_ratatui::parse(VIEW), &mut out);
        (p, out)
    }

    /// What this pane reads is mirrored to it, as every call to an agent it watches is: that is
    /// no event, so it neither reads again nor drops the text an answer has so far (#1424).
    #[test]
    fn a_copy_of_a_read_is_no_event_and_the_agents_event_of_that_name_is() {
        let (mut p, _) = panel();
        let mut out = Vec::new();
        while p.inflight.is_some() {
            p.on_reply(&json!({}), &mut out);
        }
        out.clear();
        for copy in [
            json!({"type": "list"}),
            json!({"type": "history", "limit": 5}),
        ] {
            assert!(!p.on_event(&copy, &mut out), "{copy}");
        }
        assert!(sent(&out).is_empty(), "{:?}", sent(&out));
        p.on_event(&json!({"type": "list", "source": "sched"}), &mut out);
        assert_eq!(sent(&out), vec![json!({"type": "list"})]);
    }

    /// An event that comes while the same read is out has the block read once more: that
    /// read's answer may be from before it (#1424).
    #[test]
    fn an_event_during_a_read_of_the_same_block_reads_it_again() {
        let (mut p, _) = panel();
        let mut out = Vec::new();
        while p.inflight.is_some() {
            p.on_reply(&json!({}), &mut out);
        }
        out.clear();
        let fired = json!({"type": "tick"});
        p.on_event(&fired, &mut out);
        assert_eq!(sent(&out), vec![json!({"type": "list"})]);
        p.on_event(&fired, &mut out);
        p.on_event(&fired, &mut out);
        assert_eq!(sent(&out).len(), 1, "one call at a time");
        p.on_reply(&json!({"jobs": []}), &mut out);
        assert_eq!(sent(&out).len(), 2, "read again, once");
        p.on_reply(&json!({"jobs": [{"target": "late"}]}), &mut out);
        assert_eq!(sent(&out).len(), 2, "then nothing is asked");
        assert!(drawn(&p).contains("late"));
    }

    fn drawn(p: &RatatuiPanel) -> String {
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(40, 16)).unwrap();
        term.draw(|f| with_cx(|cx| p.render(f, f.area(), cx)))
            .unwrap();
        term.backend()
            .buffer()
            .content()
            .chunks(40)
            .map(|r| r.iter().map(|c| c.symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn a_view_reads_its_blocks_one_call_at_a_time_and_each_reply_lands_in_its_block() {
        let (mut p, out) = panel();
        // one read out; the next goes when its reply is in
        assert_eq!(sent(&out), vec![json!({"type": "list"})]);
        let mut out = Vec::new();
        assert!(p.on_reply(
            &json!({"jobs": [{"id": "j1", "target": "agent_a"}]}),
            &mut out
        ));
        assert_eq!(sent(&out), vec![json!({"type": "history"})]);
        let mut out = Vec::new();
        p.on_reply(&json!({"history": [{"result": "all_done"}]}), &mut out);
        assert!(out.is_empty());
        let text = drawn(&p);
        assert!(
            text.contains("agent_a") && text.contains("all_done"),
            "{text}"
        );
        assert!(p.needs().watch && !p.needs().rows);
    }

    #[test]
    fn an_event_reads_the_blocks_its_type_maps_and_the_star() {
        let (mut p, _) = panel();
        let mut out = Vec::new();
        p.on_reply(&json!({"jobs": []}), &mut out);
        p.on_reply(&json!({"history": []}), &mut out);
        let mut out = Vec::new();
        assert!(p.on_event(&json!({"type": "fired"}), &mut out));
        assert_eq!(
            sent(&out),
            vec![json!({"type": "history"})],
            "its type's blocks first, then the star's"
        );
        // the star's block follows the first answer
        let mut out = Vec::new();
        p.on_reply(&json!({"history": []}), &mut out);
        assert_eq!(sent(&out), vec![json!({"type": "list"})]);
        p.on_reply(&json!({"jobs": []}), &mut Vec::new());
        let mut out = Vec::new();
        assert!(p.on_event(&json!({"type": "other"}), &mut out));
        assert_eq!(
            sent(&out),
            vec![json!({"type": "list"})],
            "an event no type names reads the star's blocks"
        );
    }

    #[test]
    fn enter_sends_the_row_call_into_its_block_and_down_moves_the_selection() {
        let (mut p, _) = panel();
        let mut out = Vec::new();
        p.on_reply(
            &json!({"jobs": [{"id": "j1", "target": "a"}, {"id": "j2", "target": "b"}]}),
            &mut out,
        );
        p.on_reply(&json!({"history": []}), &mut out);
        let mut out = Vec::new();
        with_cx(|cx| {
            assert_eq!(p.on_key(key(K::Down), cx, &mut out), Handled::Yes);
            assert_eq!(p.on_key(key(K::Down), cx, &mut out), Handled::Yes);
            assert_eq!(p.on_key(key(K::Enter), cx, &mut out), Handled::Yes);
        });
        assert_eq!(sent(&out), vec![json!({"type": "history", "job_id": "j2"})]);
        let mut out = Vec::new();
        p.on_reply(&json!({"history": [{"result": "for_j2"}]}), &mut out);
        assert!(drawn(&p).contains("for_j2"));
    }

    /// #1242: scrolled back from the end, the rows hold and the down mark shows; End goes
    /// back to the end and follows again.
    #[test]
    fn a_scrolled_back_table_shows_the_down_mark_and_end_returns_to_the_end() {
        let (mut p, _) = panel();
        let mut out = Vec::new();
        p.on_reply(
            &json!({"jobs": [{"id": "j1", "target": "a"}, {"id": "j2", "target": "b"}, {"id": "j3", "target": "c"}]}),
            &mut out,
        );
        p.on_reply(&json!({"history": []}), &mut out);
        assert!(!drawn(&p).contains('↓'), "at the end: no mark");
        with_cx(|cx| {
            assert_eq!(p.on_key(key(K::Up), cx, &mut out), Handled::Yes);
        });
        assert!(p.state.borrow().is_scrolled("jobs"));
        assert!(drawn(&p).contains("↓ new"), "{}", drawn(&p));
        with_cx(|cx| {
            assert_eq!(p.on_key(key(K::End), cx, &mut out), Handled::Yes);
        });
        assert!(!p.state.borrow().is_scrolled("jobs"));
        assert_eq!(p.state.borrow().selected("jobs"), Some(2));
        assert!(!drawn(&p).contains('↓'));
    }

    #[test]
    fn the_input_takes_the_text_and_enter_sends_it_at_the_named_arg() {
        let (mut p, _) = panel();
        let mut out = Vec::new();
        p.on_reply(&json!({"jobs": []}), &mut out);
        p.on_reply(&json!({"history": []}), &mut out);
        assert!(!p.text_input(), "the focus is on the table");
        assert!(
            p.tab(true) && p.tab(true) && !p.tab(true),
            "the third block is the last; the shell's ring goes on from there"
        );
        assert!(p.text_input());
        let mut out = Vec::new();
        with_cx(|cx| {
            for c in "hi!".chars() {
                p.on_key(key(K::Char(c)), cx, &mut out);
            }
            p.on_key(key(K::Backspace), cx, &mut out);
            assert!(out.is_empty());
            assert_eq!(p.on_key(key(K::Enter), cx, &mut out), Handled::Yes);
        });
        assert_eq!(
            sent(&out),
            vec![json!({"type": "search", "limit": 3, "query": "hi"})]
        );
        // the reply goes to the block `into` names
        let mut out = Vec::new();
        p.on_reply(&json!({"history": [{"result": "from_say"}]}), &mut out);
        assert!(drawn(&p).contains("from_say"));
        // Esc leaves the field; keys are the panel's again
        with_cx(|cx| {
            p.on_key(key(K::Esc), cx, &mut out);
            assert!(!p.text_input());
            assert_eq!(p.on_key(key(K::Char('x')), cx, &mut out), Handled::No);
        });
        assert_eq!(p.focus(), 2);
    }

    #[test]
    fn an_input_with_no_into_sends_its_verb_and_its_reply_reads_every_block_again() {
        const SEND_VIEW: &str = r#"{
          "layout": {"direction": "Vertical", "constraints": [{"Length": 6}, {"Length": 4}]},
          "blocks": [
            {"id": "rows", "widget": "list", "title": "Rows", "read": {"verb": "list"}, "items": "rows", "item": [{"path": "text"}]},
            {"id": "say", "widget": "paragraph", "title": "Say", "input": {"verb": "send", "arg": "text", "args": {"client_id": "$client"}}}
          ]
        }"#;
        let mut p = RatatuiPanel::new("sched".into(), "me_tab");
        let mut out = Vec::new();
        p.set_view(fantastic_ratatui::parse(SEND_VIEW), &mut out);
        assert_eq!(sent(&out), vec![json!({"type": "list"})]);
        p.on_reply(&json!({"rows": []}), &mut Vec::new());
        assert!(p.tab(true) && p.text_input());
        let mut out = Vec::new();
        with_cx(|cx| {
            for c in "yo".chars() {
                p.on_key(key(K::Char(c)), cx, &mut out);
            }
            assert_eq!(p.on_key(key(K::Enter), cx, &mut out), Handled::Yes);
        });
        assert_eq!(
            sent(&out),
            vec![json!({"type": "send", "text": "yo", "client_id": "me_tab"})]
        );
        // the reply to the send is not shown in a block; the read blocks are asked again
        let mut out = Vec::new();
        assert!(p.on_reply(&json!({"ok": true}), &mut out));
        assert_eq!(sent(&out), vec![json!({"type": "list"})]);
        p.on_reply(&json!({"rows": [{"text": "after_send"}]}), &mut Vec::new());
        assert!(drawn(&p).contains("after_send"));
    }

    #[test]
    fn r_while_a_read_is_out_drops_that_reply_and_reads_every_block_again() {
        let (mut p, out) = panel();
        assert_eq!(sent(&out), vec![json!({"type": "list"})]);
        let mut out = Vec::new();
        with_cx(|cx| p.on_key(key(K::Char('r')), cx, &mut out));
        assert!(sent(&out).is_empty(), "the call out is not sent twice");
        // the old call's reply is dropped, then the reads go again from the first block
        let mut out = Vec::new();
        assert!(p.on_reply(
            &json!({"jobs": [{"id": "stale", "target": "old_target"}]}),
            &mut out
        ));
        assert_eq!(sent(&out), vec![json!({"type": "list"})]);
        let mut out = Vec::new();
        p.on_reply(
            &json!({"jobs": [{"id": "j1", "target": "agent_a"}]}),
            &mut out,
        );
        assert_eq!(sent(&out), vec![json!({"type": "history"})]);
        p.on_reply(
            &json!({"history": [{"result": "all_done"}]}),
            &mut Vec::new(),
        );
        let text = drawn(&p);
        assert!(
            text.contains("agent_a") && text.contains("all_done") && !text.contains("old_target"),
            "{text}"
        );
    }

    #[test]
    fn a_refused_read_shows_the_kernels_words_and_a_bad_view_draws_its_refusal() {
        let (mut p, _) = panel();
        let mut out = Vec::new();
        p.on_reply(
            &json!({"error": "not_allowed", "reason": "no_line"}),
            &mut out,
        );
        let text = drawn(&p);
        assert!(text.contains("refused: not_allowed (no_line)"), "{text}");
        // a refused read after a good one leaves the block as it was
        p.on_reply(
            &json!({"history": [{"result": "kept_text"}]}),
            &mut Vec::new(),
        );
        let mut out = Vec::new();
        p.on_event(&json!({"type": "fired"}), &mut out);
        p.on_reply(&json!({"error": "not_allowed"}), &mut Vec::new());
        assert!(drawn(&p).contains("kept_text"));
        let mut out = Vec::new();
        p.set_view(fantastic_ratatui::parse(r#"{"blocks": 3}"#), &mut out);
        assert!(out.is_empty());
        let text = drawn(&p);
        assert!(text.contains("ratatui view"), "{text}");
        with_cx(|cx| assert_eq!(p.on_key(key(K::Char('r')), cx, &mut out), Handled::No));
    }

    #[test]
    fn an_append_block_takes_each_delta_text_without_a_read_and_a_mapped_event_empties_it() {
        const LIVE_VIEW: &str = r#"{
          "layout": {"direction": "Vertical", "constraints": [{"Length": 4}, {"Length": 6}]},
          "blocks": [
            {"id": "rows", "widget": "list", "title": "Rows", "read": {"verb": "rows"}, "items": "rows", "item": [{"path": "content"}]},
            {"id": "live", "widget": "paragraph", "title": "Pass", "read": {"verb": "status"},
             "lines": [[{"text": "phase "}, {"path": "current.phase"}]],
             "append": {"event": "part_delta", "path": "text"}}
          ],
          "on": {"part_start": ["live"], "part_end": ["rows", "live"]}
        }"#;
        let mut p = RatatuiPanel::new("chat".into(), "me_tab");
        let mut out = Vec::new();
        p.set_view(fantastic_ratatui::parse(LIVE_VIEW), &mut out);
        p.on_reply(&json!({"rows": []}), &mut Vec::new());
        p.on_reply(&json!({"current": {"phase": "thinking"}}), &mut Vec::new());
        // the part opens: the pass is read again
        let mut out = Vec::new();
        assert!(p.on_event(&json!({"type": "part_start", "kind": "text"}), &mut out));
        assert_eq!(sent(&out), vec![json!({"type": "status"})]);
        // deltas land before that read's reply and send nothing
        let mut out = Vec::new();
        assert!(p.on_event(
            &json!({"type": "part_delta", "text": "streamed_"}),
            &mut out
        ));
        assert!(p.on_event(&json!({"type": "part_delta", "text": "words"}), &mut out));
        assert!(out.is_empty(), "a delta reads nothing");
        p.on_reply(&json!({"current": {"phase": "streaming"}}), &mut Vec::new());
        let text = drawn(&p);
        assert!(
            text.contains("phase streaming") && text.contains("streamed_words"),
            "{text}"
        );
        // the part ends: its text is emptied and the conversation and the pass are read
        let mut out = Vec::new();
        assert!(p.on_event(&json!({"type": "part_end"}), &mut out));
        assert_eq!(sent(&out), vec![json!({"type": "rows"})]);
        assert!(!drawn(&p).contains("streamed_words"));
        p.on_reply(
            &json!({"rows": [{"content": "streamed_words"}]}),
            &mut Vec::new(),
        );
        p.on_reply(&json!({"current": {"phase": "done"}}), &mut Vec::new());
        let text = drawn(&p);
        assert_eq!(
            text.matches("streamed_words").count(),
            1,
            "the row only:\n{text}"
        );
        // the next part starts from nothing; a new view starts from nothing too
        p.on_event(
            &json!({"type": "part_delta", "text": "left_over"}),
            &mut Vec::new(),
        );
        p.on_event(&json!({"type": "part_start"}), &mut Vec::new());
        assert!(!drawn(&p).contains("left_over"));
        p.on_event(
            &json!({"type": "part_delta", "text": "left_over"}),
            &mut Vec::new(),
        );
        p.set_view(
            fantastic_ratatui::parse(&LIVE_VIEW.replace("\"Pass\"", "\"Now\"")),
            &mut Vec::new(),
        );
        assert!(!drawn(&p).contains("left_over"));
        // an event no block maps or appends is not taken
        assert!(!p.on_event(&json!({"type": "token", "text": "x"}), &mut Vec::new()));
    }

    #[test]
    fn a_reply_with_no_call_out_is_not_taken_and_a_same_view_changes_nothing() {
        let (mut p, _) = panel();
        let mut out = Vec::new();
        p.on_reply(&json!({"jobs": []}), &mut out);
        p.on_reply(&json!({"history": []}), &mut out);
        assert!(!p.on_reply(&json!({"x": 1}), &mut out));
        let mut out = Vec::new();
        p.set_view(fantastic_ratatui::parse(VIEW), &mut out);
        assert!(out.is_empty());
    }
}
