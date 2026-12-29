//! The ratatui view: the JSON an agent's bundle ships (`Handler::ratatui`, answered in the
//! `ratatui` key of the kernel's `renderer` reply) and a terminal front end draws.
//!
//! The view is a template. Each block names one read of the agent's own verbs and how the
//! reply maps onto one ratatui widget; the front end performs the reads, this crate parses
//! the view ([`parse`]) and draws it from the replies it is given ([`draw`]) into a
//! [`ratatui::buffer::Buffer`]. Nothing here does I/O.

mod draw;
mod path;
mod types;

pub use draw::{draw, draw_refusal};
pub use path::{fill_client, fill_row, fill_watcher, text_at, value_at};
pub use types::{
    Append, Call, Column, Enter, Field, Input, Layout, On, RatatuiBlock, RatatuiSpan, RatatuiView,
    Widget,
};

use std::collections::{HashMap, HashSet};

use serde_json::Value;

/// Parse and check a view: unknown keys are refused, block ids are unique, every block
/// carries what its widget draws from, and every block id the view names exists.
///
/// # Errors
/// A sentence naming what is wrong, to be drawn in place of the view ([`draw_refusal`]).
pub fn parse(source: &str) -> Result<RatatuiView, String> {
    let view: RatatuiView =
        serde_json::from_str(source).map_err(|e| format!("ratatui view: {e}"))?;
    view.check()?;
    Ok(view)
}

/// Draw `view` from `replies` at `width` x `height` with a fresh state and return the
/// buffer's rows as text: what a unit test of a bundle's view reads.
#[must_use]
pub fn render_lines(view: &RatatuiView, replies: &Replies, width: u16, height: u16) -> Vec<String> {
    render_lines_in(view, replies, &mut ViewState::default(), width, height)
}

/// [`render_lines`] with a given `state` (focus, selections, inputs, appended text).
#[must_use]
pub fn render_lines_in(
    view: &RatatuiView,
    replies: &Replies,
    state: &mut ViewState,
    width: u16,
    height: u16,
) -> Vec<String> {
    let area = ratatui::layout::Rect::new(0, 0, width, height);
    let mut buf = ratatui::buffer::Buffer::empty(area);
    draw(view, replies, state, area, &mut buf);
    (0..height)
        .map(|y| {
            (0..width)
                .map(|x| buf[(x, y)].symbol().to_string())
                .collect::<String>()
        })
        .collect()
}

/// What the front end has read: the latest reply of each block's `read`, by block id.
pub type Replies = HashMap<String, Value>;

/// What the front end keeps between draws: which block has focus, each table's and list's
/// selection (and whether it follows the end of its rows), each input's text and each
/// `append` block's appended text.
#[derive(Debug, Default)]
pub struct ViewState {
    /// Index into the view's blocks of the block that takes keys.
    pub focus: usize,
    pub(crate) tables: HashMap<String, ratatui::widgets::TableState>,
    /// Each list's drawn line under the selection, and its scroll offset (the selected item
    /// is in `tables`, a list's as a table's).
    pub(crate) lists: HashMap<String, ratatui::widgets::ListState>,
    /// How many lines each item of a list took at its last draw.
    heights: HashMap<String, Vec<usize>>,
    /// The line of a list's selected item the selection is on; absent, its last one.
    line: HashMap<String, usize>,
    pub(crate) inputs: HashMap<String, String>,
    /// Blocks whose rows were scrolled back from the end: they stay where they are. Every
    /// other table and list sits on its last row and moves with new rows.
    pub(crate) scrolled: HashSet<String>,
    pub(crate) appended: HashMap<String, String>,
}

impl ViewState {
    /// Focus the next block (wrapping).
    pub fn focus_next(&mut self, view: &RatatuiView) {
        if !view.blocks.is_empty() {
            self.focus = (self.focus + 1) % view.blocks.len();
        }
    }

    /// Focus the previous block (wrapping).
    pub fn focus_prev(&mut self, view: &RatatuiView) {
        if !view.blocks.is_empty() {
            self.focus = (self.focus + view.blocks.len() - 1) % view.blocks.len();
        }
    }

    /// The text typed into block `id`'s input.
    #[must_use]
    pub fn input_text(&self, id: &str) -> &str {
        self.inputs.get(id).map_or("", String::as_str)
    }

    /// Replace the text of block `id`'s input.
    pub fn set_input(&mut self, id: &str, text: &str) {
        self.inputs.insert(id.to_string(), text.to_string());
    }

    /// Add `text` to the end of block `id`'s appended text.
    pub fn append(&mut self, id: &str, text: &str) {
        self.appended
            .entry(id.to_string())
            .or_default()
            .push_str(text);
    }

    /// Empty block `id`'s appended text.
    pub fn clear_appended(&mut self, id: &str) {
        self.appended.remove(id);
    }

    /// The text appended to block `id` since it was last emptied.
    #[must_use]
    pub fn appended_text(&self, id: &str) -> &str {
        self.appended.get(id).map_or("", String::as_str)
    }

    /// Whether the table or list `id` was scrolled back from its end: it holds its row, and
    /// new rows do not move it.
    #[must_use]
    pub fn is_scrolled(&self, id: &str) -> bool {
        self.scrolled.contains(id)
    }

    /// The selected row index of the table or list `id`.
    #[must_use]
    pub fn selected(&self, id: &str) -> Option<usize> {
        self.tables
            .get(id)
            .and_then(ratatui::widgets::TableState::selected)
    }

    /// Move the selection of the table or list `id` by `delta` over `len` rows, clamped; a
    /// drawn list moves by line, through the lines of each item. A block that follows its
    /// end starts from the last row. A move off the end is a scroll back: the block stays
    /// there until the selection is moved to the end again.
    pub fn move_selection(&mut self, id: &str, delta: isize, len: usize) {
        if len == 0 {
            self.empty(id);
            return;
        }
        if let Some(heights) = self.heights.get(id).filter(|h| h.len() == len) {
            let last = heights.iter().sum::<usize>().saturating_sub(1);
            let mut line = self
                .drawn_line(id)
                .unwrap_or(last)
                .saturating_add_signed(delta)
                .min(last);
            let mut at = 0;
            while line >= heights[at] {
                line -= heights[at];
                at += 1;
            }
            if line + 1 < heights[at] {
                self.line.insert(id.to_string(), line);
            } else {
                self.line.remove(id);
            }
            self.select_at(id, at, len);
            return;
        }
        let at = self
            .selected(id)
            .unwrap_or(len - 1)
            .saturating_add_signed(delta)
            .min(len - 1);
        self.select_at(id, at, len);
    }

    /// Put the selection of the table or list `id` on row `at` of `len`, so it is on screen.
    pub fn select(&mut self, id: &str, at: usize, len: usize) {
        self.line.remove(id);
        self.select_at(id, at, len);
    }

    /// The selected line of list `id` among all its drawn lines.
    fn drawn_line(&self, id: &str) -> Option<usize> {
        let (heights, at) = (self.heights.get(id)?, self.selected(id)?);
        let last = heights.get(at)?.saturating_sub(1);
        let line = self.line.get(id).map_or(last, |l| (*l).min(last));
        Some(heights[..at].iter().sum::<usize>() + line)
    }

    /// The draw's step for a list: its items take `heights` lines; the widget selects the
    /// selected one of them.
    pub(crate) fn lay_lines(&mut self, id: &str, heights: Vec<usize>) {
        self.heights.insert(id.to_string(), heights);
        let line = self.drawn_line(id);
        self.lists.entry(id.to_string()).or_default().select(line);
    }

    /// The table or list `id` has no rows: nothing is selected.
    fn empty(&mut self, id: &str) {
        self.tables.remove(id);
        self.lists.remove(id);
        self.line.remove(id);
    }

    fn select_at(&mut self, id: &str, at: usize, len: usize) {
        if at + 1 >= len && !self.line.contains_key(id) {
            self.scrolled.remove(id);
        } else {
            self.scrolled.insert(id.to_string());
        }
        self.tables
            .entry(id.to_string())
            .or_default()
            .select(Some(at));
    }

    /// The draw's step for a table or list of `len` rows: a block that was not scrolled back
    /// selects its last row (so the end is on screen and new rows move it), a scrolled one
    /// keeps its row, held inside the rows.
    pub(crate) fn follow(&mut self, id: &str, len: usize) {
        if len == 0 {
            self.empty(id);
            return;
        }
        let at = match self.selected(id).filter(|_| self.scrolled.contains(id)) {
            Some(i) if i < len => i,
            _ => {
                self.line.remove(id);
                len - 1
            }
        };
        self.select_at(id, at, len);
    }

    /// The row of block `id` under the selection, from its reply.
    #[must_use]
    pub fn selected_row<'a>(
        &self,
        block: &RatatuiBlock,
        replies: &'a Replies,
    ) -> Option<&'a Value> {
        let path = block.rows.as_deref().or(block.items.as_deref())?;
        let reply = replies.get(&block.id)?;
        value_at(reply, path)?
            .as_array()?
            .get(self.selected(&block.id)?)
    }
}
