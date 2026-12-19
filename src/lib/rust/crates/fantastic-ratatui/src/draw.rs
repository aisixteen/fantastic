//! The pure draw: a view, the replies read for it and the state, into a `Buffer`.

use std::collections::BTreeMap;

use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{
    Block, Borders, Gauge, List, ListItem, Paragraph, Row, StatefulWidget, Table, Widget as _, Wrap,
};
use serde_json::Value;

use crate::path::{text_at, value_at};
use crate::types::{RatatuiBlock, RatatuiSpan, RatatuiView, Widget};
use crate::{Replies, ViewState};

/// Draw `view` into `area` of `buf`. A block with no reply yet draws from `null` (empty
/// paths); the focused block's border is highlighted.
pub fn draw(
    view: &RatatuiView,
    replies: &Replies,
    state: &mut ViewState,
    area: Rect,
    buf: &mut Buffer,
) {
    let parts = Layout::default()
        .direction(view.layout.direction)
        .constraints(view.layout.constraints.clone())
        .split(area);
    for (i, (b, rect)) in view.blocks.iter().zip(parts.iter()).enumerate() {
        draw_block(
            b,
            replies.get(&b.id).unwrap_or(&Value::Null),
            state,
            i == state.focus,
            *rect,
            buf,
        );
    }
}

/// Draw a refusal (a view that did not parse, a read that failed) in place of a view.
pub fn draw_refusal(message: &str, area: Rect, buf: &mut Buffer) {
    let block = Block::default()
        .borders(Borders::ALL)
        .title("ratatui view")
        .border_style(Style::default().fg(Color::Red));
    Paragraph::new(message.to_string())
        .block(block)
        .wrap(Wrap { trim: false })
        .render(area, buf);
}

fn frame(b: &RatatuiBlock, focused: bool) -> Block<'static> {
    let mut border = b.style.unwrap_or_default();
    if focused {
        border = border.add_modifier(Modifier::BOLD);
    }
    let block = Block::default().borders(Borders::ALL).border_style(border);
    match &b.title {
        Some(t) => block.title(t.clone()),
        None => block,
    }
}

/// The mark at the bottom edge of a table or list scrolled back from its end (#1242): new
/// rows do not move it; End (or a move to the last row) goes back and follows again.
const DOWN_MARK: &str = "↓ new";

/// `block` with the [`DOWN_MARK`] when block `id` is scrolled back from its end.
fn marked(block: Block<'static>, state: &ViewState, id: &str) -> Block<'static> {
    if state.is_scrolled(id) {
        block.title_bottom(Line::from(DOWN_MARK).right_aligned())
    } else {
        block
    }
}

fn span<'a>(s: &RatatuiSpan, root: &Value) -> Span<'a> {
    let text = match (&s.text, &s.path) {
        (Some(t), _) => t.clone(),
        (None, Some(p)) => text_at(root, p),
        (None, None) => String::new(),
    };
    let mut style = s.style.unwrap_or_default();
    if let Some(of) = s.style_of.as_ref().and_then(|m| m.get(&text)) {
        style = style.patch(*of);
    }
    Span::styled(one_line(&text), style)
}

/// A value's text on one line: a line break is a space and a tab four, so no control
/// character reaches a buffer cell.
fn one_line(text: &str) -> String {
    text.replace("\r\n", " ")
        .replace(['\n', '\r'], " ")
        .replace('\t', "    ")
}

/// `text` cut into rows of at most `width` cells: a line break starts a row, a tab is four
/// spaces, and any other control character is dropped, so none reaches a buffer cell.
fn wrapped(text: &str, width: u16) -> Vec<String> {
    let width = usize::from(width.max(1));
    let mut rows = Vec::new();
    if text.is_empty() {
        return rows;
    }
    for src in text.split('\n') {
        let mut row = String::new();
        let mut used = 0;
        for c in src
            .replace('\t', "    ")
            .chars()
            .filter(|c| !c.is_control())
        {
            let w = Span::raw(c.to_string()).width();
            if used + w > width && !row.is_empty() {
                rows.push(std::mem::take(&mut row));
                used = 0;
            }
            row.push(c);
            used += w;
        }
        rows.push(row);
    }
    rows
}

fn line<'a>(spans: &[RatatuiSpan], root: &Value) -> Line<'a> {
    Line::from(spans.iter().map(|s| span(s, root)).collect::<Vec<_>>())
}

fn cell_style(of: Option<&BTreeMap<String, Style>>, text: &str) -> Style {
    of.and_then(|m| m.get(text)).copied().unwrap_or_default()
}

fn array<'a>(reply: &'a Value, path: Option<&str>) -> &'a [Value] {
    path.and_then(|p| value_at(reply, p))
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

fn draw_block(
    b: &RatatuiBlock,
    reply: &Value,
    state: &mut ViewState,
    focused: bool,
    area: Rect,
    buf: &mut Buffer,
) {
    let block = frame(b, focused);
    match b.widget {
        Widget::Paragraph => {
            let mut lines: Vec<Line> = b.lines.iter().flatten().map(|l| line(l, reply)).collect();
            let mut input = None;
            if b.input.is_some() {
                let mut text = state.input_text(&b.id).to_string();
                if focused {
                    text.push('\u{258F}');
                }
                input = Some(Line::from(text));
            }
            if b.append.is_some() {
                // the rows left inside the border after the other lines: the end of the
                // appended text is drawn, its start scrolls off the top
                let inner = block.inner(area);
                let width = usize::from(inner.width.max(1));
                let taken: usize = lines
                    .iter()
                    .chain(input.as_ref())
                    .map(|l| l.width().div_ceil(width).max(1))
                    .sum();
                let room = usize::from(inner.height).saturating_sub(taken);
                let rows = wrapped(state.appended_text(&b.id), inner.width);
                let from = rows.len().saturating_sub(room);
                lines.extend(rows.into_iter().skip(from).map(Line::from));
            }
            lines.extend(input);
            Paragraph::new(Text::from(lines))
                .block(block)
                .wrap(Wrap { trim: false })
                .render(area, buf);
        }
        Widget::Table => {
            let selected = Style::default().add_modifier(Modifier::REVERSED);
            if let Some(cols) = &b.columns {
                let header = Row::new(cols.iter().map(|c| c.label.clone()))
                    .style(Style::default().add_modifier(Modifier::BOLD));
                let data = array(reply, b.rows.as_deref());
                state.follow(&b.id, data.len());
                let block = marked(block, state, &b.id);
                let rows: Vec<Row> = data
                    .iter()
                    .map(|r| {
                        Row::new(cols.iter().map(|c| {
                            let t = text_at(r, &c.path);
                            let st = cell_style(c.style_of.as_ref(), &t);
                            ratatui::widgets::Cell::from(one_line(&t)).style(st)
                        }))
                    })
                    .collect();
                let widths: Vec<Constraint> = cols.iter().map(|c| c.width).collect();
                let table = Table::new(rows, widths)
                    .header(header)
                    .block(block)
                    .row_highlight_style(selected);
                StatefulWidget::render(
                    table,
                    area,
                    buf,
                    state.tables.entry(b.id.clone()).or_default(),
                );
            } else {
                let rows: Vec<Row> = b
                    .fields
                    .iter()
                    .flatten()
                    .map(|f| Row::new([f.label.clone(), one_line(&text_at(reply, &f.path))]))
                    .collect();
                let table = Table::new(rows, [Constraint::Percentage(30), Constraint::Fill(1)])
                    .block(block)
                    .row_highlight_style(selected);
                StatefulWidget::render(
                    table,
                    area,
                    buf,
                    state.tables.entry(b.id.clone()).or_default(),
                );
            }
        }
        Widget::List => {
            let spans = b.item.as_deref().unwrap_or(&[]);
            let data = array(reply, b.items.as_deref());
            state.follow(&b.id, data.len());
            let block = marked(block, state, &b.id);
            let items: Vec<ListItem> = data
                .iter()
                .map(|it| ListItem::new(line(spans, it)))
                .collect();
            let list = List::new(items)
                .block(block)
                .highlight_style(Style::default().add_modifier(Modifier::REVERSED));
            StatefulWidget::render(
                list,
                area,
                buf,
                state.lists.entry(b.id.clone()).or_default(),
            );
        }
        Widget::Gauge => {
            let num = |p: &Option<String>| {
                p.as_deref()
                    .and_then(|p| value_at(reply, p))
                    .and_then(Value::as_f64)
            };
            let ratio = match &b.ratio {
                Some(_) => num(&b.ratio),
                None => num(&b.value)
                    .zip(num(&b.max))
                    .filter(|(_, m)| *m > 0.0)
                    .map(|(v, m)| v / m),
            };
            let label = b.label.as_deref().map(|l| {
                Span::raw(
                    line(l, reply)
                        .spans
                        .iter()
                        .map(|s| s.content.as_ref())
                        .collect::<String>(),
                )
            });
            let mut g = Gauge::default()
                .block(block)
                .ratio(ratio.unwrap_or(0.0).clamp(0.0, 1.0));
            if let Some(l) = label {
                g = g.label(l);
            }
            g.render(area, buf);
        }
    }
}
