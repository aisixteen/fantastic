//! THE PANEL FOR AN AGENT NOBODY TAUGHT THIS SHELL ABOUT.
//!
//! It shows the agent's own self-description — its sentence, its verbs with their
//! argument lines, its reach — and lets the human call any of them. That is the
//! whole point: an agent written after this binary was compiled is usable the day
//! it exists, because the kernel describes itself and this pane renders the
//! description rather than a hard-coded form.
//!
//! It is also the honest fallback for the transport spine. A leg has no
//! conversation and no files; what it has is a reflect, and this shows it.
//!
//! THE DEFAULT VIEW (design decision): what the agent IS and WHO IT TALKS TO —
//! header (id, its sentence), the last call, its LINES (`can`: one line per
//! target, as the kernel wrote it; its own tree it reaches by position, never
//! written), its verbs, and its rows.

use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};
use ratatui::Frame;
use serde_json::Value;

use crate::ev::Cmd;
use crate::panel::{Cx, Handled, Needs, Panel, PanelKind};
use crate::theme;
use fantastic_host::model::AgentId;

pub struct GenericPanel {
    agent: AgentId,
    scroll: u16,
    /// The verb the cursor is on, so `Enter` in the composer can prefill it.
    pub cursor: usize,
    /// WHAT THE LAST CALL ANSWERED, verbatim. A refusal included — it is the
    /// kernel's answer, not an exception, and it renders here rather than being
    /// swallowed.
    pub last: Option<Value>,
}

impl GenericPanel {
    pub fn new(agent: AgentId) -> Self {
        Self {
            agent,
            scroll: 0,
            cursor: 0,
            last: None,
        }
    }

    /// The verbs this agent declares, in the order the kernel listed them.
    pub fn verbs(reflect: Option<&Value>) -> Vec<(String, String)> {
        let Some(v) = reflect
            .and_then(|r| r.get("verbs"))
            .and_then(Value::as_object)
        else {
            return Vec::new();
        };
        v.iter()
            .map(|(k, d)| {
                let doc = d
                    .as_str()
                    .map(str::to_string)
                    .unwrap_or_else(|| d.to_string());
                (k.clone(), doc)
            })
            .collect()
    }

    fn lines<'a>(&self, cx: &'a Cx<'_>) -> Vec<Line<'a>> {
        let Some(r) = cx.reflect else {
            return vec![Line::from(Span::styled(
                "  reading this agent's self-description…",
                Style::default().fg(theme::DIM),
            ))];
        };
        let mut out = Vec::new();
        let label = |t: &str| {
            Line::from(Span::styled(
                format!("  ── {t} "),
                Style::default()
                    .fg(theme::LABEL)
                    .add_modifier(Modifier::BOLD),
            ))
        };

        // HEADER: who.
        out.push(Line::from(vec![Span::styled(
            format!("  {}  ", self.agent),
            Style::default().fg(theme::FG).add_modifier(Modifier::BOLD),
        )]));
        if let Some(s) = r.get("sentence").and_then(Value::as_str) {
            out.push(Line::from(Span::styled(
                format!("  {s}"),
                Style::default().fg(theme::FG),
            )));
        }
        out.push(Line::from(""));

        // FIRST after the header, not last. It is what the human just did: below
        // a long verb list it was off-screen and read as the call having done
        // nothing (measured 2026-09-13 on exec_bridge).
        if let Some(v) = &self.last {
            let refused = v.get("error").and_then(Value::as_str).is_some();
            out.push(Line::from(Span::styled(
                if refused {
                    "  LAST CALL — REFUSED"
                } else {
                    "  LAST CALL"
                },
                Style::default()
                    .fg(if refused { theme::FAILED } else { theme::LABEL })
                    .add_modifier(Modifier::BOLD),
            )));
            let body = serde_json::to_string_pretty(v).unwrap_or_else(|_| v.to_string());
            for l in body.lines() {
                out.push(Line::from(Span::styled(
                    format!("    {l}"),
                    Style::default().fg(if refused { theme::FAILED } else { theme::FG }),
                )));
            }
            out.push(Line::from(""));
        }

        // ITS LINES — a refusal you can predict is a refusal you do not have to
        // earn. The kernel's own `can`, verbatim, one line per target.
        out.push(label("LINES · may reach"));
        let lines = r.get("can").and_then(Value::as_object);
        if lines.is_none_or(serde_json::Map::is_empty) {
            out.push(Line::from(Span::styled(
                "    no line (its own tree only)",
                Style::default().fg(theme::DIM),
            )));
        }
        for (target, level) in lines.into_iter().flatten() {
            let shown = level.as_object().and_then(|l| l.iter().next()).map_or_else(
                || compact(level),
                |(lvl, v)| format!("{lvl}: {}", compact(v)),
            );
            out.push(Line::from(vec![
                Span::styled(format!("    {target:<14}"), Style::default().fg(theme::FG)),
                Span::styled(shown, Style::default().fg(theme::DIM)),
            ]));
        }
        out.push(Line::from(""));

        let verbs = Self::verbs(Some(r));
        if verbs.is_empty() {
            out.push(Line::from(Span::styled(
                "  this agent declares no verbs of its own.",
                Style::default().fg(theme::DIM),
            )));
        } else {
            out.push(label("VERBS"));
            for (i, (name, doc)) in verbs.iter().enumerate() {
                let sel = i == self.cursor;
                let style = if sel {
                    Style::default()
                        .fg(theme::SELECT)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme::FG)
                };
                out.push(Line::from(vec![
                    Span::styled(if sel { "  ▸ " } else { "    " }, style),
                    Span::styled(name.clone(), style),
                ]));
                out.push(Line::from(Span::styled(
                    format!("      {doc}"),
                    Style::default().fg(theme::DIM),
                )));
            }
        }

        // ROWS: the count and the newest few, so an agent that does talk is
        // never drawn as empty.
        if let Some(rows) = cx.store.rows_of(cx.agent).filter(|r| r.count > 0) {
            out.push(Line::from(""));
            out.push(label(&format!(
                "ROWS · {} · newest {}",
                rows.count,
                rows.newest.len()
            )));
            for row in &rows.newest {
                // A call row carries no content; its verb (and name) is what it says.
                let said = row
                    .content
                    .clone()
                    .filter(|c| !c.is_empty())
                    .or_else(|| {
                        row.verb.clone().map(|v| match &row.name {
                            Some(n) => format!("{v} · {n}"),
                            None => v,
                        })
                    })
                    .unwrap_or_default();
                let head: String = said.chars().take(80).collect::<String>().replace('\n', " ");
                out.push(Line::from(Span::styled(
                    format!(
                        "    {:>5}  {:<7} {head}",
                        row.id,
                        row.kind.as_deref().unwrap_or("")
                    ),
                    Style::default().fg(theme::DIM),
                )));
            }
        }

        out
    }
}

/// A grant rendered on one line. `"*"` stays `"*"`; a list stays a list.
fn compact(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(a) => a
            .iter()
            .map(|x| x.as_str().unwrap_or("?").to_string())
            .collect::<Vec<_>>()
            .join(", "),
        other => other.to_string(),
    }
}

impl Panel for GenericPanel {
    fn kind(&self) -> PanelKind {
        PanelKind::Generic
    }

    fn needs(&self) -> Needs {
        // Rows too: the default view shows their count and the newest few, and
        // an agent with none costs an empty list.
        Needs {
            rows: true,
            watch: false,
        }
    }

    fn on_key(
        &mut self,
        k: crossterm::event::KeyEvent,
        cx: &Cx<'_>,
        _out: &mut Vec<Cmd>,
    ) -> Handled {
        use crossterm::event::KeyCode as K;
        let n = Self::verbs(cx.reflect).len();
        match k.code {
            K::Down | K::Char('j') if n > 0 => {
                self.cursor = (self.cursor + 1).min(n - 1);
                Handled::Yes
            }
            K::Up | K::Char('k') if n > 0 => {
                self.cursor = self.cursor.saturating_sub(1);
                Handled::Yes
            }
            K::PageDown => {
                self.scroll = self.scroll.saturating_add(10);
                Handled::Yes
            }
            K::PageUp => {
                self.scroll = self.scroll.saturating_sub(10);
                Handled::Yes
            }
            K::Char('g') => {
                self.scroll = 0;
                self.cursor = 0;
                Handled::Yes
            }
            _ => Handled::No,
        }
    }

    fn on_event(&mut self, _payload: &Value, _out: &mut Vec<Cmd>) -> bool {
        false
    }

    fn on_select(&mut self, _cx: &Cx<'_>, out: &mut Vec<Cmd>) {
        out.push(Cmd::Reflect {
            agent: self.agent.clone(),
        });
    }

    fn on_reply(&mut self, reply: &Value, _out: &mut Vec<Cmd>) -> bool {
        // A reflect is not a call result — it is this pane's own subject, already
        // rendered above. Anything else is an answer the human asked for.
        if reply.get("verbs").is_some() && reply.get("sentence").is_some() {
            return false;
        }
        self.last = Some(reply.clone());
        self.scroll = 0;
        true
    }

    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }

    fn render(&self, f: &mut Frame<'_>, area: Rect, cx: &Cx<'_>) {
        let lines = self.lines(cx);
        f.render_widget(
            Paragraph::new(lines)
                .wrap(Wrap { trim: false })
                .scroll((self.scroll, 0)),
            area,
        );
    }

    fn status(&self, cx: &Cx<'_>) -> Option<String> {
        let n = Self::verbs(cx.reflect).len();
        Some(format!("{} · {n} verbs", self.agent))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn verbs_come_from_the_reflect_in_kernel_order() {
        let r = json!({"verbs":{"start":"args: command:str","stop":"no args"}});
        let v = GenericPanel::verbs(Some(&r));
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].0, "start");
        assert_eq!(v[0].1, "args: command:str");
    }

    #[test]
    fn an_agent_with_no_verbs_is_not_an_error() {
        assert!(GenericPanel::verbs(None).is_empty());
        assert!(GenericPanel::verbs(Some(&json!({}))).is_empty());
    }

    #[test]
    fn a_grant_renders_as_the_kernel_wrote_it() {
        assert_eq!(compact(&json!("*")), "*");
        assert_eq!(compact(&json!(["boot", "reflect"])), "boot, reflect");
    }

    fn text(lines: &[Line<'_>]) -> String {
        lines
            .iter()
            .map(|l| {
                l.spans
                    .iter()
                    .map(|s| s.content.as_ref())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn the_default_view_shows_who_it_is_and_who_it_talks_to() {
        let r = json!({
            "sentence": "reads and writes files under a root",
            "can": {"exec": {"call": ["read_stream"]}, "memory": {"call": ["append", "read"]}},
            "verbs": {"read_stream": "args: path", "list": "args: path?"},
        });
        let p = GenericPanel::new("files".into());
        let store = crate::store::Store::default();
        let a: AgentId = "files".into();
        let cx = Cx {
            agent: &a,
            store: &store,
            reflect: Some(&r),
        };
        let t = text(&p.lines(&cx));
        for want in ["files", "LINES · may reach", "read_stream", "VERBS"] {
            assert!(t.contains(want), "default view lacks {want:?}:\n{t}");
        }
        assert!(
            t.contains("exec          call: read_stream"),
            "a line shows its level and verbs:\n{t}"
        );
        assert!(t.contains("memory        call: append, read"), "{t}");
    }

    /// #1328: the shell keeps of an agent's rows what this panel draws, their count and the
    /// newest few, so its memory does not grow with the kernel's calls.
    #[test]
    fn the_rows_kept_are_the_ones_drawn_however_many_were_read() {
        let a: AgentId = "root".into();
        let mut store = crate::store::Store::default();
        let read = |store: &mut crate::store::Store, ids: std::ops::Range<i64>| {
            for id in ids {
                let row = json!({"id": id, "agent": "root", "kind": "settle", "parent": id - 1,
                                 "ts": 1.0, "outcome": {"status": "completed"}});
                store.apply_page(&a, vec![serde_json::from_value(row).unwrap()]);
            }
        };
        read(&mut store, 100_000..100_100);
        let held = format!("{store:?}").len();
        read(&mut store, 100_100..101_000);
        assert!(
            format!("{store:?}").len() < held + 10,
            "the store grew with the rows read"
        );
        let r = json!({});
        let cx = Cx {
            agent: &a,
            store: &store,
            reflect: Some(&r),
        };
        let t = text(&GenericPanel::new(a.clone()).lines(&cx));
        assert!(t.contains("ROWS · 1000 · newest 3"), "{t}");
        for (id, drawn) in [(100_996, false), (100_997, true), (100_999, true)] {
            assert_eq!(t.contains(&id.to_string()), drawn, "{id}:\n{t}");
        }
    }

    #[test]
    fn selecting_the_agent_asks_for_its_reflect() {
        let mut p = GenericPanel::new("rest".into());
        let store = crate::store::Store::default();
        let a: AgentId = "rest".into();
        let cx = Cx {
            agent: &a,
            store: &store,
            reflect: None,
        };
        let mut out = Vec::new();
        p.on_select(&cx, &mut out);
        assert!(matches!(&out[0], Cmd::Reflect { agent } if agent == "rest"));
    }

    /// What the last call answered is on the pane, a refusal marked as one, until the next
    /// answer; the agent's own reflect is no answer.
    #[test]
    fn the_last_answer_is_shown_and_a_refusal_is_marked() {
        let store = crate::store::Store::default();
        let a: AgentId = "exec".into();
        let r = json!({"sentence": "runs commands", "verbs": {"start": "args: command"}});
        let cx = Cx {
            agent: &a,
            store: &store,
            reflect: Some(&r),
        };
        let mut p = GenericPanel::new(a.clone());
        assert!(!p.on_reply(&r, &mut Vec::new()), "a reflect is no answer");
        assert!(!text(&p.lines(&cx)).contains("LAST CALL"));

        // the heading and the lines of the answer under it, and their colours
        let shown = |p: &GenericPanel| {
            let lines = p.lines(&cx);
            let at = lines
                .iter()
                .position(|l| text(std::slice::from_ref(l)).contains("LAST CALL"))
                .expect("the answer");
            let end = at
                + lines[at..]
                    .iter()
                    .position(|l| l.spans.is_empty() || l.spans[0].content.is_empty())
                    .unwrap();
            let colours: Vec<_> = lines[at..end].iter().map(|l| l.spans[0].style.fg).collect();
            (text(&lines[at..end]), colours)
        };
        p.scroll = 10;
        let refused = json!({"error": "not allowed", "reason": "not_allowed"});
        assert!(p.on_reply(&refused, &mut Vec::new()));
        assert_eq!(p.scroll, 0, "the answer is in sight");
        let (t, colours) = shown(&p);
        assert!(t.starts_with("  LAST CALL — REFUSED\n"), "{t}");
        assert!(t.contains("\"error\": \"not allowed\""), "{t}");
        assert!(
            colours.iter().all(|c| *c == Some(theme::FAILED)),
            "{colours:?}"
        );

        assert!(p.on_reply(&json!({"job_id": 4}), &mut Vec::new()));
        let (t, colours) = shown(&p);
        assert!(t.starts_with("  LAST CALL\n"), "{t}");
        assert!(
            t.contains("\"job_id\": 4") && !t.contains("not allowed"),
            "{t}"
        );
        assert!(!colours.contains(&Some(theme::FAILED)), "{colours:?}");
    }

    /// The cursor stays on the verbs the agent has; an agent with none leaves the arrows to
    /// the shell.
    #[test]
    fn the_verb_cursor_stays_on_the_verbs() {
        use crossterm::event::{KeyCode as K, KeyEvent, KeyModifiers};
        let store = crate::store::Store::default();
        let a: AgentId = "exec".into();
        let r = json!({"verbs": {"start": "", "stop": ""}});
        let mut p = GenericPanel::new(a.clone());
        let press = |p: &mut GenericPanel, code: K, reflect: Option<&Value>| {
            let cx = Cx {
                agent: &a,
                store: &store,
                reflect,
            };
            let k = KeyEvent::new(code, KeyModifiers::NONE);
            let handled = p.on_key(k, &cx, &mut Vec::new());
            (handled, p.cursor, p.scroll)
        };
        let r = Some(&r);
        assert_eq!(press(&mut p, K::Up, r), (Handled::Yes, 0, 0));
        assert_eq!(press(&mut p, K::Down, r), (Handled::Yes, 1, 0));
        assert_eq!(press(&mut p, K::Down, r), (Handled::Yes, 1, 0), "the last");
        assert_eq!(press(&mut p, K::PageDown, r), (Handled::Yes, 1, 10));
        assert_eq!(press(&mut p, K::Down, None), (Handled::No, 1, 10));
        assert_eq!(press(&mut p, K::Char('g'), r), (Handled::Yes, 0, 0));
        assert_eq!(press(&mut p, K::PageUp, r), (Handled::Yes, 0, 0));
        assert_eq!(press(&mut p, K::Esc, r), (Handled::No, 0, 0));
    }
}
