//! ONE KEY TABLE. The help overlay renders THIS, so the help cannot drift from
//! the behaviour — a binding that is not in the table does not exist, and one
//! that is in it is documented by construction.
//!
//! Two exit gestures, both deliberate: `Ctrl-C` twice inside a second, or `q`
//! held down. A single stray `Ctrl-C` never kills a session, and `q` never quits
//! while you are typing.
//!
//! `Ctrl-A` is a prefix, armed for exactly one key, shown in the statusline while
//! it is armed. The dangerous things live behind it.

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use crate::app::{App, Focus, Link};
use crate::ev::Cmd;
use crate::panel::Handled;
use crate::ui::composer::{Mode, Palette};

/// One documented binding.
pub struct Binding {
    pub scope: &'static str,
    pub keys: &'static str,
    pub does: &'static str,
}

/// The keys of a quit in the terminal that RUNS the kernel, and in one attached to it.
pub const QUIT: &[Binding] = &[
    Binding {
        scope: "any",
        keys: "Ctrl-C ×2",
        does: "quit: the kernel and every agent stop (two quick presses)",
    },
    Binding {
        scope: "any",
        keys: "q held",
        does: "the same (not while typing)",
    },
];
/// See [`QUIT`].
pub const DETACH: &[Binding] = &[
    Binding {
        scope: "any",
        keys: "Ctrl-C ×2",
        does: "detach; the kernel keeps running (two quick presses)",
    },
    Binding {
        scope: "any",
        keys: "q held",
        does: "the same (not while typing)",
    },
    Binding {
        scope: "any",
        keys: "Ctrl-A d",
        does: "detach; the kernel keeps running",
    },
];

/// THE TABLE. `ui::help` renders it verbatim, after [`QUIT`] or [`DETACH`] ([`bindings`]).
pub const TABLE: &[Binding] = &[
    Binding {
        scope: "any",
        keys: "Tab / Shift-Tab",
        does: "cycle focus: kernels, tree, panel, composer",
    },
    Binding {
        scope: "any",
        keys: "? / F1",
        does: "this help",
    },
    Binding {
        scope: "any",
        keys: "R",
        does: "re-read everything from the kernel",
    },
    Binding {
        scope: "any",
        keys: "Ctrl-L",
        does: "force a full redraw",
    },
    Binding {
        scope: "any",
        keys: "Ctrl-A m",
        does: "mouse capture (stops native copy)",
    },
    Binding {
        scope: "any",
        keys: "mouse wheel",
        does: "scroll what is under the pointer (tree rows, AI messages); focus stays",
    },
    Binding {
        scope: "tree",
        keys: "↑ ↓ / k j",
        does: "move",
    },
    Binding {
        scope: "tree",
        keys: "→ l / ← h",
        does: "expand / collapse",
    },
    Binding {
        scope: "tree",
        keys: "Enter",
        does: "select: the right pane becomes this agent's UI",
    },
    Binding {
        scope: "tree",
        keys: "/",
        does: "filter by substring",
    },
    Binding {
        scope: "tree",
        keys: "T",
        does: "type into the open terminal (Esc hands it back)",
    },
    Binding {
        scope: "kernels",
        keys: "↑ ↓ / j k",
        does: "move between kernels",
    },
    Binding {
        scope: "kernels",
        keys: "Enter",
        does: "open the kernel list: each kernel's guid and how it is connected",
    },
    Binding {
        scope: "tree",
        keys: "v",
        does: "sidebar: tree ↔ flat",
    },
    Binding {
        scope: "tree",
        keys: "< / >",
        does: "sidebar: collapse to the rail / expand",
    },
    Binding {
        scope: "tree",
        keys: "g / G",
        does: "first / last",
    },
    Binding {
        scope: "ai",
        keys: "↑ ↓",
        does: "move the outline cursor",
    },
    Binding {
        scope: "ai",
        keys: "End",
        does: "back to the newest row: new rows follow again (↓ new shows while scrolled up)",
    },
    Binding {
        scope: "ai",
        keys: "Space",
        does: "pin open / unpin — a pin survives the next fold",
    },
    Binding {
        scope: "ai",
        keys: "Enter",
        does: "narrow into a thread, or open a body",
    },
    Binding {
        scope: "ai",
        keys: "Esc",
        does: "widen one level, then leave the pane",
    },
    Binding {
        scope: "ai",
        keys: "z",
        does: "zoom: all, decisions, roots",
    },
    Binding {
        scope: "ai",
        keys: "v",
        does: "show only what the model can see",
    },
    Binding {
        scope: "ai",
        keys: "S",
        does: "stop this agent's work",
    },
    Binding {
        scope: "ai",
        keys: "t",
        does: "read the thought behind the line (💭)",
    },
    Binding {
        scope: "ai",
        keys: "C",
        does: "clear: a new thread (nothing deleted — recall pages back)",
    },
    Binding {
        scope: "terminal",
        keys: "Ctrl-F",
        does: "take over the keyboard",
    },
    Binding {
        scope: "takeover",
        keys: "Esc",
        does: "hand the keyboard back",
    },
    Binding {
        scope: "files",
        keys: "↑ ↓ Enter",
        does: "browse and open",
    },
    Binding {
        scope: "files",
        keys: "← h / r",
        does: "up a directory / refresh",
    },
    Binding {
        scope: "composer",
        keys: "Enter",
        does: "send to the selected agent",
    },
    Binding {
        scope: "composer",
        keys: "@ / /",
        does: "agent palette / verb palette",
    },
    Binding {
        scope: "composer",
        keys: "/q …",
        does: "send explicitly queued behind the running pass",
    },
    Binding {
        scope: "composer",
        keys: "↑ ↓",
        does: "history",
    },
    Binding {
        scope: "composer",
        keys: "Ctrl-U / Ctrl-W",
        does: "kill line / kill word",
    },
    Binding {
        scope: "composer",
        keys: "Esc",
        does: "leave the composer",
    },
];

/// Every binding as the help shows it, `(scope, keys, does)`: the way out of a terminal attached
/// to the kernel (`remote`) or of its own, [`TABLE`], and what the resource file words.
pub fn bindings(remote: bool) -> Vec<(&'static str, &'static str, String)> {
    let quit = if remote { DETACH } else { QUIT };
    let words = [
        ("questions", "Ctrl-N", crate::text("asks.help", &[])),
        (
            "questions",
            "1-9 / Enter / n / Esc",
            crate::text("asks.help_keys", &[]),
        ),
    ];
    quit.iter()
        .chain(TABLE)
        .map(|b| (b.scope, b.keys, b.does.to_string()))
        .chain(words)
        .collect()
}

pub fn handle(app: &mut App, e: Event) {
    match e {
        Event::Key(k) if k.kind == KeyEventKind::Press => key(app, k),
        // A paste is TEXT, never a trigger: it must not spring a palette or run a
        // binding, however it happens to start.
        Event::Paste(s) => paste(app, &s),
        Event::Resize(_, _) => app.dirty = true,
        Event::Mouse(m)
            if app.mouse
                && m.kind
                    == crossterm::event::MouseEventKind::Down(
                        crossterm::event::MouseButton::Left,
                    ) =>
        {
            click(app, m.column, m.row)
        }
        Event::Mouse(m)
            if app.mouse
                && matches!(
                    m.kind,
                    crossterm::event::MouseEventKind::ScrollUp
                        | crossterm::event::MouseEventKind::ScrollDown
                ) =>
        {
            wheel(
                app,
                m.column,
                m.row,
                m.kind == crossterm::event::MouseEventKind::ScrollUp,
            )
        }
        _ => {}
    }
}

/// A paste goes where a key would: the terminal that has the keyboard, a panel's open text
/// field, the agent list's filter, the composer. The two fields are one line each, so they
/// take its characters and none of its line breaks.
fn paste(app: &mut App, s: &str) {
    if app.focus == Focus::Term {
        let mut out = Vec::new();
        if let Some(t) = app
            .named
            .term
            .as_ref()
            .and_then(|id| app.panels.get_mut(id))
            .and_then(|p| {
                p.as_any_mut()
                    .downcast_mut::<crate::panel::terminal::TerminalPanel>()
            })
        {
            t.paste(s, &mut out);
        }
        app.out_extend(out);
    } else if app.asks_typing() {
        app.ask_paste(s);
    } else if panel_typing(app) || app.filtering {
        let into = if panel_typing(app) {
            panel_key
        } else {
            crate::ui::left::agents::filter_key
        };
        for c in s.chars().filter(|c| !c.is_control()) {
            into(app, KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }
    } else if app.focus == Focus::Composer {
        app.composer.insert_str(s);
    } else {
        return;
    }
    app.dirty = true;
}

fn key(app: &mut App, k: KeyEvent) {
    let now = std::time::Instant::now();
    // ── Ctrl-A, armed for one key ────────────────────────────────────────
    if app.prefix {
        app.prefix = false;
        app.dirty = true;
        match k.code {
            KeyCode::Char('m') => {
                app.mouse = !app.mouse;
                app.note(if app.mouse {
                    "mouse capture ON — your terminal's own selection and copy stop working."
                } else {
                    "mouse capture off — native selection and copy work again."
                });
            }
            KeyCode::Char('d') => {
                // DETACH, never shutdown: only a terminal attached to the kernel can
                // leave it running
                if app.remote {
                    app.quit_or_detach();
                } else {
                    app.note("nothing to detach from: the kernel runs in this terminal, and a quit (Ctrl-C twice) stops it and every agent.");
                }
            }
            _ => app.note(ctrl_a_hint(app.remote)),
        }
        return;
    }
    if k.code == KeyCode::Char('a') && k.modifiers.contains(KeyModifiers::CONTROL) {
        app.prefix = true;
        app.dirty = true;
        return;
    }

    // ── the terminal has the keyboard: EVERYTHING goes to it (Ctrl-C too —
    // it belongs to the program running there), except Esc, which hands the
    // keyboard back.
    if app.focus == Focus::Term {
        term_key(app, k);
        return;
    }

    if quit_gesture(app, k, now) {
        return;
    }

    // ── the help overlay swallows the next key ───────────────────────────
    if app.help {
        app.help = false;
        app.dirty = true;
        return;
    }

    // ── the next open question, from every focus (#1260); then the question's own keys ──
    if k.code == KeyCode::Char('n') && k.modifiers.contains(KeyModifiers::CONTROL) {
        app.ask_next();
        app.dirty = true;
        return;
    }
    if app.asks_typing() {
        crate::asks::key(app, k);
        return;
    }

    // ── a panel's open text field takes every key (no shortcut swallows a
    // character of what is typed) ─────────────────────────────────────────
    if panel_typing(app) {
        panel_key(app, k);
        return;
    }

    // ── the agent list's filter is a text field while it is open ─────────
    if app.filtering {
        crate::ui::left::agents::filter_key(app, k);
        return;
    }

    // ── global, in every focus ───────────────────────────────────────────
    match k.code {
        KeyCode::Char('?') | KeyCode::F(1) if app.focus != Focus::Composer => {
            app.help = true;
            app.dirty = true;
            return;
        }
        KeyCode::Char('l') if k.modifiers.contains(KeyModifiers::CONTROL) => {
            app.dirty = true;
            return;
        }
        KeyCode::Char('R') if app.focus != Focus::Composer => {
            app.stale = true;
            app.note("re-reading every agent from the kernel.");
            return;
        }
        KeyCode::Tab | KeyCode::BackTab => {
            let forward = k.code == KeyCode::Tab;
            // a panel with blocks of its own moves its focus first; at its edge the ring goes on
            if !panel_tab(app, forward) {
                app.focus = next_focus(app, forward);
            }
            app.dirty = true;
            return;
        }
        _ => {}
    }

    // a pane that left the tree (its agent deleted) holds no focus: the ring's home takes it
    if !matches!(app.focus, Focus::Term | Focus::Asks) && !focus_ring(app).contains(&app.focus) {
        app.focus = next_focus(app, true);
    }
    match app.focus {
        Focus::Kernels | Focus::Tree => {
            if let Some(p) = crate::ui::left::sidebar::focused(app) {
                p.key(app, k);
            }
        }
        Focus::Panel => panel_key(app, k),
        Focus::Asks => crate::asks::key(app, k),
        Focus::Composer => composer_key(app, k),
        Focus::Term => term_key(app, k),
    }
}

/// THE FOCUS RING: the left pane's parts in their order (the kernel list, the agent list),
/// then the panel and the composer. From the terminal both ways go to the agent list (or the
/// ring's first stop when there is none).
pub fn focus_ring(app: &App) -> Vec<Focus> {
    let mut ring: Vec<Focus> = crate::ui::left::sidebar::parts_of(app)
        .iter()
        .map(crate::ui::left::sidebar::Part::focus)
        .collect();
    ring.extend([Focus::Panel, Focus::Composer]);
    ring
}

/// Where Tab (`forward`) or Shift-Tab moves the focus.
pub fn next_focus(app: &App, forward: bool) -> Focus {
    let ring = focus_ring(app);
    let home = if ring.contains(&Focus::Tree) {
        Focus::Tree
    } else {
        ring[0]
    };
    if app.focus == Focus::Term {
        return home;
    }
    // the questions are part of the selected chat's pane
    let at = if app.focus == Focus::Asks {
        Focus::Panel
    } else {
        app.focus
    };
    let Some(i) = ring.iter().position(|f| *f == at) else {
        return home;
    };
    let n = ring.len();
    ring[if forward {
        (i + 1) % n
    } else {
        (i + n - 1) % n
    }]
}

/// A key while the terminal below the page has the keyboard.
fn term_key(app: &mut App, k: KeyEvent) {
    let Some((id, mut p)) = app
        .named
        .term
        .clone()
        .and_then(|id| app.panels.remove(&id).map(|p| (id, p)))
    else {
        app.focus = Focus::Tree;
        return;
    };
    let mut out = Vec::new();
    {
        let cx = app.cx(&id);
        p.on_key(k, &cx, &mut out);
    }
    let still = p
        .as_any_mut()
        .downcast_mut::<crate::panel::terminal::TerminalPanel>()
        .is_some_and(|t| t.takeover);
    app.panels.insert(id, p);
    app.out_extend(out);
    if !still {
        app.focus = Focus::Tree;
    }
    app.dirty = true;
}

/// Two Ctrl-C inside this window exit. One is a cancel, two is a quit.
pub const DOUBLE_PRESS_MS: u64 = 400;
/// Key auto-repeat arrives faster than this; a slower `q` restarts the streak.
pub const Q_REPEAT_MS: u64 = 220;
/// Hold `q` this many repeats to quit.
pub const Q_HOLD_STREAK: u8 = 12;

/// True when this Ctrl-C should exit: the previous one landed inside the
/// double-press window. Pure — the caller owns the clock and the last stamp.
pub fn ctrl_c_exits(last: Option<std::time::Instant>, now: std::time::Instant) -> bool {
    last.is_some_and(|t| now.duration_since(t) < std::time::Duration::from_millis(DOUBLE_PRESS_MS))
}

/// The next `q`-hold streak, given the previous streak and the last `q`. A press
/// within `Q_REPEAT_MS` extends the run (auto-repeat means the key is held); a
/// slower press restarts at 1. The caller exits once this reaches
/// `Q_HOLD_STREAK`. Pure.
pub fn q_hold_streak(prev: u8, last: Option<std::time::Instant>, now: std::time::Instant) -> u8 {
    if last.is_some_and(|t| now.duration_since(t) < std::time::Duration::from_millis(Q_REPEAT_MS)) {
        prev.saturating_add(1)
    } else {
        1
    }
}

/// What `Ctrl-A` arms, in a terminal attached to the kernel (`remote`) or in its own.
pub fn ctrl_a_hint(remote: bool) -> &'static str {
    if remote {
        "Ctrl-A: m mouse · d detach"
    } else {
        "Ctrl-A: m mouse"
    }
}

/// Two quick presses of `Ctrl-C` ([`DOUBLE_PRESS_MS`]), or `q` held. Returns true if the key
/// was consumed.
fn quit_gesture(app: &mut App, k: KeyEvent, now: std::time::Instant) -> bool {
    if k.code == KeyCode::Char('c') && k.modifiers.contains(KeyModifiers::CONTROL) {
        if ctrl_c_exits(app.last_ctrl_c, now) {
            app.quit_or_detach();
        } else {
            app.note(if app.remote {
                "press Ctrl-C again to detach — the kernel keeps running."
            } else {
                "press Ctrl-C again to quit — the kernel and every agent stop."
            });
        }
        app.last_ctrl_c = Some(now);
        app.dirty = true;
        return true;
    }
    // Never while typing: `q` is a letter in the composer, the filter and a
    // panel's open text field.
    if k.code == KeyCode::Char('q')
        && app.focus != Focus::Composer
        && !app.filtering
        && !app.asks_typing()
        && !panel_typing(app)
    {
        app.q_streak = q_hold_streak(app.q_streak, app.last_q, now);
        app.last_q = Some(now);
        if app.q_streak >= Q_HOLD_STREAK {
            app.quit_or_detach();
            return true;
        }
    }
    false
}

/// Tab (`forward`) or Shift-Tab with the panel focused: the panel's own inner focus moved.
fn panel_tab(app: &mut App, forward: bool) -> bool {
    if app.focus != Focus::Panel {
        return false;
    }
    let Some(agent) = app.selected().cloned() else {
        return false;
    };
    app.panels.get_mut(&agent).is_some_and(|p| p.tab(forward))
}

/// The focused panel has a text field open.
fn panel_typing(app: &App) -> bool {
    app.focus == Focus::Panel
        && app
            .selected()
            .and_then(|a| app.panels.get(a))
            .is_some_and(|p| p.text_input())
}

fn panel_key(app: &mut App, k: KeyEvent) {
    let Some(agent) = app.selected().cloned() else {
        return;
    };
    // The panel is taken out so the borrow of `app` for its context is clean.
    let Some(mut p) = app.panels.remove(&agent) else {
        app.focus = Focus::Tree;
        return;
    };
    let mut out = Vec::new();
    let handled = {
        let cx = app.cx(&agent);
        p.on_key(k, &cx, &mut out)
    };
    app.panels.insert(agent, p);
    app.out_extend(out);
    app.dirty = true;
    if handled == Handled::Yes {
        return;
    }
    // A key the panel did not want: only `Esc` means anything here, and it means
    // "give the tree back".
    if k.code == KeyCode::Esc {
        app.focus = Focus::Tree;
    }
}

fn composer_key(app: &mut App, k: KeyEvent) {
    use KeyCode as K;
    // A palette is a completion for the token being typed: Esc closes it, Enter
    // takes the highlighted option, and the arrows move within it instead of
    // walking history. Typing a space closes it (see `Composer::insert`), which is
    // what lets `Enter` mean SEND on a finished line.
    if app.composer.palette != Palette::None {
        let len = palette_len(app);
        match k.code {
            K::Esc => {
                app.composer.palette = Palette::None;
                app.dirty = true;
                return;
            }
            K::Enter => {
                // Nothing matches what was typed, or what was typed IS the
                // option: either way there is nothing left to complete, so Enter
                // means send. Completing an already-complete word and making the
                // human press Enter twice is the kind of surprise that reads as a
                // dropped keystroke.
                if len == 0 || palette_exact(app) {
                    app.composer.palette = Palette::None;
                    app.submit();
                } else {
                    commit_palette(app);
                }
                app.dirty = true;
                return;
            }
            K::Down | K::Up => {
                app.composer
                    .palette_move(if k.code == K::Down { 1 } else { -1 }, len);
                app.dirty = true;
                return;
            }
            _ => {}
        }
    }
    match k.code {
        K::Esc => {
            if app.composer.palette != Palette::None {
                app.composer.palette = Palette::None;
            } else {
                app.focus = Focus::Panel;
            }
        }
        K::Enter if k.modifiers.contains(KeyModifiers::ALT) => app.composer.insert('\n'),
        K::Enter => app.submit(),
        K::Backspace => app.composer.backspace(),
        K::Delete => app.composer.delete(),
        K::Left => app.composer.left(),
        K::Right => app.composer.right(),
        K::Home => app.composer.home(),
        K::End => app.composer.end(),
        K::Up => app.composer.recall_back(),
        K::Down => app.composer.recall_forward(),
        K::Char('u') if k.modifiers.contains(KeyModifiers::CONTROL) => app.composer.kill_line(),
        K::Char('w') if k.modifiers.contains(KeyModifiers::CONTROL) => app.composer.kill_word(),
        K::Char('e') if k.modifiers.contains(KeyModifiers::CONTROL) => app.composer.end(),
        K::Char(c) => app.composer.insert(c),
        _ => {}
    }
    app.dirty = true;
}

/// Put the palette's choice into the line. The agent palette retargets by writing
/// the id; the verb palette writes `/` and the verb, which makes the line a verb call.
fn commit_palette(app: &mut App) {
    let pick = match &app.composer.palette {
        Palette::Agents { query, sel } => {
            let opts = agent_options(app, query);
            opts.get(*sel).cloned().map(|a| (true, a))
        }
        Palette::Verbs { query, sel } => {
            let opts = verb_options(app, query);
            opts.get(*sel).cloned().map(|v| (false, v))
        }
        Palette::None => None,
    };
    app.composer.palette = Palette::None;
    let Some((is_agent, name)) = pick else { return };
    if is_agent {
        // Move the selection: addressing an agent IS selecting it, so the pane and
        // the message never disagree about who is being talked to.
        if let Some(i) = app.trows.iter().position(|r| r.id == name) {
            app.sel = i;
            let kind = app.trows[i].kind;
            app.select(name, kind);
            // the line typed so far is now the named agent's line (#1251 step 3)
            app.composer_retarget();
        }
        // Drop the `@` the human typed to open the palette.
        app.composer.kill_word();
    } else {
        app.composer.kill_word();
        app.composer.insert_str(&format!("/{name} "));
    }
}

/// TRUE when what the human typed is already exactly the highlighted option.
fn palette_exact(app: &App) -> bool {
    let (opts, q, sel) = match &app.composer.palette {
        Palette::Agents { query, sel } => (agent_options(app, query), query, *sel),
        Palette::Verbs { query, sel } => (verb_options(app, query), query, *sel),
        Palette::None => return false,
    };
    opts.get(sel).map(|o| o == q).unwrap_or(false)
}

/// How many options the open palette currently lists.
fn palette_len(app: &App) -> usize {
    match &app.composer.palette {
        Palette::Agents { query, .. } => agent_options(app, query).len(),
        Palette::Verbs { query, .. } => verb_options(app, query).len(),
        Palette::None => 0,
    }
}

pub fn agent_options(app: &App, query: &str) -> Vec<String> {
    let q = query.to_lowercase();
    app.trows
        .iter()
        .filter(|r| r.live && r.id.to_lowercase().contains(&q))
        .map(|r| r.id.clone())
        .collect()
}

pub fn verb_options(app: &App, query: &str) -> Vec<String> {
    let q = query.to_lowercase();
    let Some(a) = app.selected() else {
        return Vec::new();
    };
    crate::panel::generic::GenericPanel::verbs(app.reflects.get(a))
        .into_iter()
        .map(|(k, _)| k)
        .filter(|k| k.to_lowercase().contains(&q))
        .collect()
}

/// The line under the composer. It states the queue truth rather than hiding it.
pub fn composer_hint(app: &App) -> String {
    if app.composer.mode == Mode::Locked {
        return "acts are unavailable: the human's own agent is not installed in this kernel."
            .into();
    }
    if app.link != Link::Up {
        return "the kernel is not answering; nothing can be sent.".into();
    }
    let busy = app
        .selected()
        .map(|a| {
            app.tasks
                .iter()
                .any(|t| &t.agent == a && crate::presence::is_work(t))
        })
        .unwrap_or(false);
    if busy && !app.composer.explicit_queue() {
        // The honest word. A second send does NOT interrupt: it waits behind the
        // pass that holds the backend's lock, linked to it but not steering it.
        return "a pass is running — this will be QUEUED behind it, not an interrupt.".into();
    }
    "Enter sends · / for a verb · @ for an agent".into()
}

impl App {
    fn out_extend(&mut self, cs: Vec<Cmd>) {
        for c in cs {
            self.push(c);
        }
    }
}

/// THE WHEEL SCROLLS WHAT IS UNDER THE POINTER, and moves no focus: over the
/// tree it moves the selection, over the page it is the page's own ↑/↓ (the AI
/// panel moves by message). One notch, one step. The terminal and the composer
/// keep their own input.
pub fn wheel(app: &mut App, x: u16, y: u16, up: bool) {
    use crate::ui::frame::{areas, hit, Hit};
    if app.help || app.screen.width == 0 {
        return;
    }
    let k = KeyEvent::new(
        if up { KeyCode::Up } else { KeyCode::Down },
        crossterm::event::KeyModifiers::NONE,
    );
    let a = areas(app, app.screen);
    match hit(&a, x, y) {
        Hit::Left(i) => {
            if !a.left[i].0.wheel(app, up) {
                return;
            }
        }
        Hit::Page if app.selected().is_some_and(|id| app.panels.contains_key(id)) => {
            panel_key(app, k)
        }
        _ => return,
    }
    app.dirty = true;
}

/// A LEFT CLICK FOCUSES WHERE IT LANDS: the sidebar (and a row there is
/// selected and opened, like Enter), the page, the terminal (it takes the
/// keyboard) or the composer.
pub fn click(app: &mut App, x: u16, y: u16) {
    use crate::ui::frame::{areas, hit, Hit};
    if app.help || app.screen.width == 0 {
        return;
    }
    let a = areas(app, app.screen);
    match hit(&a, x, y) {
        Hit::Left(i) => {
            let (p, b) = &a.left[i];
            app.focus = p.focus();
            p.click(app, crate::ui::frame::inner(*b), y);
        }
        Hit::Page => app.focus = Focus::Panel,
        Hit::Term => {
            app.focus = Focus::Term;
            if let Some(p) = app
                .named
                .term
                .as_ref()
                .and_then(|id| app.panels.get_mut(id))
            {
                if let Some(t) = p
                    .as_any_mut()
                    .downcast_mut::<crate::panel::terminal::TerminalPanel>()
                {
                    t.takeover = true;
                }
            }
        }
        Hit::Composer => app.focus = Focus::Composer,
        Hit::None => {}
    }
    app.dirty = true;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_binding_names_a_scope_a_key_and_an_effect() {
        assert!(TABLE.len() > 20);
        for b in TABLE {
            assert!(!b.scope.is_empty() && !b.keys.is_empty() && !b.does.is_empty());
            // The help is prose a human reads, so no glyph-only entries.
            assert!(
                b.does.chars().any(|c| c.is_ascii_lowercase()),
                "{:?} explains nothing",
                b.keys
            );
        }
    }

    fn key(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }

    /// #1251 step 3: picking an agent in the `@` palette carries the line typed so far to
    /// that agent; it is not left behind as the old agent's draft. A line the named agent
    /// already held goes to the shared history.
    #[test]
    fn the_agent_palette_carries_the_typed_line_to_the_agent_it_names() {
        use fantastic_host::model::TreeNode;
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
        app.sel = at(&app, "b");
        app.composer_follows();
        app.composer.insert_str("older line for b");
        app.sel = at(&app, "a");
        app.composer_follows();
        for c in "please review the diff @".chars() {
            composer_key(&mut app, key(KeyCode::Char(c)));
        }
        assert!(
            matches!(app.composer.palette, Palette::Agents { .. }),
            "@ opens the agent palette"
        );
        let to_b = agent_options(&app, "")
            .iter()
            .position(|o| o == "b")
            .expect("b is offered");
        for _ in 0..to_b {
            composer_key(&mut app, key(KeyCode::Down));
        }
        composer_key(&mut app, key(KeyCode::Enter));
        assert_eq!(
            app.selected().map(|a| a.as_str()),
            Some("b"),
            "addressing b selects b"
        );
        app.composer_follows(); // the next layout pass
        assert_eq!(
            app.composer.text, "please review the diff ",
            "the line went with the retarget"
        );
        assert_eq!(
            app.composer.history,
            vec!["older line for b"],
            "b's older line is kept in history"
        );
        app.sel = at(&app, "a");
        app.composer_follows();
        assert_eq!(app.composer.text, "", "nothing was left behind on a");
    }

    #[test]
    fn tab_walks_the_left_panes_parts_in_order_then_the_panel_and_the_composer() {
        let mut app = crate::ui::frame::tests::app();
        app.focus = Focus::Composer;
        let mut seen = Vec::new();
        for _ in 0..4 {
            app.focus = next_focus(&app, true);
            seen.push(app.focus);
        }
        assert_eq!(
            seen,
            [Focus::Kernels, Focus::Tree, Focus::Panel, Focus::Composer]
        );
        app.focus = Focus::Kernels;
        assert_eq!(
            next_focus(&app, false),
            Focus::Composer,
            "Shift-Tab goes back round"
        );
        app.focus = Focus::Term;
        assert_eq!(
            next_focus(&app, true),
            Focus::Tree,
            "from the terminal: the agent list"
        );
        // no sidebar: no stop of the left pane
        app.tree = None;
        app.focus = Focus::Panel;
        assert_eq!(next_focus(&app, true), Focus::Composer);
        assert_eq!(next_focus(&app, false), Focus::Composer);
        assert_eq!(focus_ring(&app), [Focus::Panel, Focus::Composer]);
    }

    #[test]
    fn the_kernel_list_moves_its_own_highlight_and_enter_opens_the_list_agent() {
        let mut app = crate::ui::frame::tests::app();
        app.reflow();
        app.reflects.insert("kernels".into(), serde_json::json!({"kernels": [{"guid": "g1", "name": "demo", "here": true}, {"guid": "g2aabb", "via": "ws"}]}));
        app.focus = Focus::Kernels;
        let sel = app.sel;
        crate::ui::left::kernels::key(&mut app, key(KeyCode::Down));
        crate::ui::left::kernels::key(&mut app, key(KeyCode::Down));
        assert_eq!(
            (app.ksel, app.sel),
            (1, sel),
            "the highlight stops at the last kernel; the agent selection stays"
        );
        crate::ui::left::kernels::key(&mut app, key(KeyCode::Char('g')));
        assert_eq!(app.ksel, 0);
        crate::ui::left::kernels::key(&mut app, key(KeyCode::Enter));
        assert_eq!(
            app.selected().map(String::as_str),
            Some("kernels"),
            "the kernel list's panel is on the right"
        );
        assert_eq!(app.focus, Focus::Panel);
        // the list shrank under the highlight: the next key starts from its last row
        app.focus = Focus::Kernels;
        app.ksel = 5;
        crate::ui::left::kernels::key(&mut app, key(KeyCode::Up));
        assert_eq!(app.ksel, 0, "from the last of two rows, one up");
    }

    #[test]
    fn a_focus_on_a_pane_that_left_the_tree_goes_home_on_the_next_key() {
        let mut app = crate::ui::frame::tests::app();
        app.focus = Focus::Kernels;
        app.tree = None;
        assert_eq!(
            next_focus(&app, true),
            Focus::Panel,
            "no left pane: the ring's first stop"
        );
    }

    #[test]
    fn a_click_on_the_kernel_list_focuses_it_and_highlights_the_tile_under_it() {
        let mut app = crate::ui::frame::tests::app();
        app.screen = ratatui::layout::Rect::new(0, 0, 120, 40);
        app.reflects.insert("kernels".into(), serde_json::json!({"kernels": [{"guid": "g1", "name": "demo", "here": true}, {"guid": "g2aabb", "via": "ws"}]}));
        let a = crate::ui::frame::areas(&app, app.screen);
        let kb = a.part_box(crate::ui::left::Renderer::Kernels).unwrap();
        let k = crate::ui::frame::inner(kb);
        click(
            &mut app,
            k.x + 2,
            k.y + crate::ui::left::agents::side::rail_y(1) + 1,
        );
        assert_eq!((app.focus, app.ksel), (Focus::Kernels, 1));
        click(&mut app, kb.x + 2, kb.y);
        assert_eq!(
            (app.focus, app.ksel),
            (Focus::Kernels, 1),
            "the border row: focus, no tile"
        );
    }

    #[test]
    fn ctrl_c_exits_only_inside_the_window() {
        use std::time::{Duration, Instant};
        let now = Instant::now();
        assert!(!ctrl_c_exits(None, now));
        assert!(ctrl_c_exits(
            Some(now - Duration::from_millis(DOUBLE_PRESS_MS / 2)),
            now
        ));
        assert!(!ctrl_c_exits(
            Some(now - Duration::from_millis(DOUBLE_PRESS_MS + 50)),
            now
        ));
    }

    #[test]
    fn q_hold_streak_counts_fast_repeats() {
        use std::time::{Duration, Instant};
        let now = Instant::now();
        assert_eq!(q_hold_streak(0, None, now), 1);
        assert_eq!(
            q_hold_streak(3, Some(now - Duration::from_millis(Q_REPEAT_MS / 2)), now),
            4
        );
        assert_eq!(
            q_hold_streak(9, Some(now - Duration::from_millis(Q_REPEAT_MS * 3)), now),
            1
        );
    }

    #[test]
    fn the_wheel_moves_the_selection_under_the_pointer_and_never_the_focus() {
        use fantastic_host::model::TreeNode;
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
        let sidebar = TreeNode {
            handler_module: Some(fantastic_sidebar::HANDLER_MODULE.into()),
            children: vec![TreeNode {
                handler_module: Some(fantastic_agents::HANDLER_MODULE.into()),
                ..leaf("agents")
            }],
            ..leaf("sidebar")
        };
        app.tree = Some(TreeNode {
            children: vec![leaf("a"), leaf("b"), leaf("c"), sidebar],
            ..leaf("root")
        });
        app.reflow();
        app.focus = Focus::Composer;
        let a = crate::ui::frame::areas(&app, app.screen);
        let t = crate::ui::frame::inner(a.part_box(crate::ui::left::Renderer::Agents).unwrap());
        let (x, y) = (t.x + 2, t.y + 2);
        let before = app.sel;
        wheel(&mut app, x, y, false);
        assert_eq!(
            app.sel,
            before + 1,
            "a notch down moves the selection one row"
        );
        wheel(&mut app, x, y, true);
        assert_eq!(app.sel, before);
        assert_eq!(app.focus, Focus::Composer, "scrolling moves no focus");
        // over the statusline nothing happens
        wheel(&mut app, 1, a.status.y, false);
        assert_eq!(app.sel, before);
    }

    /// A panel whose text field is open: it keeps every character it is given.
    #[derive(Default)]
    struct Field(String);

    impl crate::panel::Panel for Field {
        fn kind(&self) -> crate::panel::PanelKind {
            crate::panel::PanelKind::Generic
        }
        fn needs(&self) -> crate::panel::Needs {
            crate::panel::Needs::default()
        }
        fn on_key(
            &mut self,
            k: KeyEvent,
            _cx: &crate::panel::Cx<'_>,
            _out: &mut Vec<crate::ev::Cmd>,
        ) -> crate::panel::Handled {
            if let KeyCode::Char(c) = k.code {
                self.0.push(c);
            }
            crate::panel::Handled::Yes
        }
        fn on_event(
            &mut self,
            _payload: &serde_json::Value,
            _out: &mut Vec<crate::ev::Cmd>,
        ) -> bool {
            false
        }
        fn on_select(&mut self, _cx: &crate::panel::Cx<'_>, _out: &mut Vec<crate::ev::Cmd>) {}
        fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
            self
        }
        fn text_input(&self) -> bool {
            true
        }
        fn render(
            &self,
            _f: &mut ratatui::Frame<'_>,
            _area: ratatui::layout::Rect,
            _cx: &crate::panel::Cx<'_>,
        ) {
        }
    }

    #[test]
    fn an_open_text_field_takes_every_character_no_shortcut_swallows_one() {
        use crossterm::event::{KeyEvent, KeyEventKind, KeyEventState};
        use fantastic_host::model::TreeNode;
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
            children: vec![leaf("s")],
            ..leaf("root")
        });
        app.reflow();
        app.sel = app
            .trows
            .iter()
            .position(|r| r.id.as_str() == "s")
            .expect("the row");
        app.panels.insert("s".into(), Box::new(Field::default()));
        app.focus = Focus::Panel;
        let typed = "aRSq?Rz";
        for c in typed.chars() {
            let k = KeyEvent {
                code: KeyCode::Char(c),
                modifiers: KeyModifiers::NONE,
                kind: KeyEventKind::Press,
                state: KeyEventState::NONE,
            };
            handle(&mut app, Event::Key(k));
        }
        let p = app
            .panels
            .get_mut(&fantastic_host::model::AgentId::from("s"))
            .unwrap();
        let p = p.as_any_mut().downcast_mut::<Field>().unwrap();
        assert_eq!(p.0, typed, "every character reaches the field");
        assert!(!app.help && !app.stale, "no shortcut fired");
    }

    /// #1328: a verb picked in the `/` palette is that one line's: the next line is a message,
    /// after a send as after the line was cleared.
    #[test]
    fn a_line_after_a_picked_verb_is_a_message() {
        use crate::ev::Cmd;
        let mut app = crate::ui::frame::tests::app();
        app.reflow();
        app.focus = Focus::Composer;
        let to = app.selected().cloned().expect("a selected agent");
        app.reflects
            .insert(to, serde_json::json!({"verbs": {"stop": "ends the work"}}));
        let line = |app: &mut App, s: &str| {
            for c in s.chars() {
                composer_key(app, key(KeyCode::Char(c)));
            }
            composer_key(app, key(KeyCode::Enter));
        };
        let sent = |app: &mut App| -> Vec<serde_json::Value> {
            app.drain_cmds()
                .into_iter()
                .filter_map(|c| match c {
                    Cmd::Send { payload, .. } => Some(payload),
                    _ => None,
                })
                .collect()
        };
        sent(&mut app);
        line(&mut app, "/st"); // Enter takes the palette's option
        assert_eq!(app.composer.text, "/stop ");
        line(&mut app, "");
        assert_eq!(sent(&mut app), [serde_json::json!({"type": "stop"})]);
        line(&mut app, "stop");
        let got = sent(&mut app);
        assert_eq!(got.len(), 1, "{:?}", app.notes);
        assert_eq!(
            (&got[0]["type"], &got[0]["text"]),
            (&"send".into(), &"stop".into())
        );
        line(&mut app, "/st");
        composer_key(
            &mut app,
            KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL),
        );
        line(&mut app, "please go on");
        let got = sent(&mut app);
        assert_eq!(got.len(), 1, "{:?}", app.notes);
        assert_eq!(got[0]["text"], "please go on");
    }

    /// Ctrl-U and Ctrl-W take the palette away with the word it was completing: the word
    /// typed next and Enter are a message, not the verb the palette would have offered.
    #[test]
    fn a_killed_line_or_word_closes_the_palette_it_had_opened() {
        use crate::ev::Cmd;
        // what `/`, the kill, `sto` and Enter leave in the line, and what they sent
        let after = |kill: char| {
            let mut app = crate::ui::frame::tests::app();
            app.reflow();
            app.focus = Focus::Composer;
            let to = app.selected().cloned().expect("a selected agent");
            app.reflects
                .insert(to, serde_json::json!({"verbs": {"stop": "ends the work"}}));
            app.drain_cmds();
            composer_key(&mut app, key(KeyCode::Char('/')));
            assert!(
                matches!(app.composer.palette, Palette::Verbs { .. }),
                "/ opens the verb palette"
            );
            composer_key(
                &mut app,
                KeyEvent::new(KeyCode::Char(kill), KeyModifiers::CONTROL),
            );
            assert_eq!(app.composer.text, "", "Ctrl-{kill} empties the line");
            for c in "sto".chars() {
                composer_key(&mut app, key(KeyCode::Char(c)));
            }
            composer_key(&mut app, key(KeyCode::Enter));
            let sent: Vec<serde_json::Value> = app
                .drain_cmds()
                .into_iter()
                .filter_map(|c| match c {
                    Cmd::Send { payload, .. } => Some(payload["text"].clone()),
                    _ => None,
                })
                .collect();
            (app.composer.text.clone(), sent)
        };
        let message = (String::new(), vec![serde_json::json!("sto")]);
        assert_eq!(
            [after('u'), after('w')],
            [message.clone(), message],
            "Ctrl-U, then Ctrl-W: the line left and the texts sent"
        );
    }

    /// #1328: a paste goes where a key would: the terminal that has the keyboard (as one
    /// write, marked when its program asked for that), a panel's open field, the list's filter.
    #[test]
    fn a_paste_goes_where_the_keys_go() {
        use crate::ev::Cmd;
        use crate::panel::terminal::TerminalPanel;
        let paste = |app: &mut App, s: &str| handle(app, Event::Paste(s.into()));
        let typed = |app: &mut App| -> Vec<String> {
            app.drain_cmds()
                .into_iter()
                .filter_map(|c| match c {
                    Cmd::Typed { data, .. } => Some(data),
                    _ => None,
                })
                .collect()
        };
        let mut app = crate::ui::frame::tests::app();
        app.reflow();
        let mut t = TerminalPanel::new("term".into());
        t.attach(11, "");
        t.takeover = true;
        app.named.term = Some("term".into());
        app.panels.insert("term".into(), Box::new(t));
        app.focus = Focus::Term;
        paste(&mut app, "ls\necho é");
        assert_eq!(typed(&mut app), ["ls\recho é"]);
        app.panels
            .get_mut("term")
            .unwrap()
            .as_any_mut()
            .downcast_mut::<TerminalPanel>()
            .unwrap()
            .feed(b"\x1b[?2004h");
        paste(&mut app, "a\r\nb");
        assert_eq!(typed(&mut app), ["\x1b[200~a\rb\x1b[201~"]);

        let to = app.selected().cloned().expect("a selected agent");
        app.panels.insert(to.clone(), Box::new(Field::default()));
        app.focus = Focus::Panel;
        paste(&mut app, "aRq?\n");
        let p = app.panels.get_mut(&to).unwrap();
        assert_eq!(p.as_any_mut().downcast_mut::<Field>().unwrap().0, "aRq?");

        app.focus = Focus::Tree;
        app.filtering = true;
        paste(&mut app, "wor\n");
        assert_eq!(app.filter.as_deref(), Some("wor"));
    }

    /// #1318: the terminal that runs the kernel never says it outlives a quit, and its
    /// `Ctrl-A d` ends nothing; an attached one detaches.
    #[test]
    fn what_a_quit_does_is_said_for_the_terminal_it_is_pressed_in() {
        use crossterm::event::{KeyEvent, KeyModifiers};
        let press = |app: &mut App, c: char, m: KeyModifiers| {
            handle(app, Event::Key(KeyEvent::new(KeyCode::Char(c), m)));
        };
        for remote in [false, true] {
            let mut app = App::new();
            app.remote = remote;
            press(&mut app, 'c', KeyModifiers::CONTROL);
            let said = app.notes.last().unwrap().clone();
            assert_eq!(said.contains("the kernel keeps running"), remote, "{said}");
            press(&mut app, 'a', KeyModifiers::CONTROL);
            press(&mut app, 'd', KeyModifiers::NONE);
            assert!(!app.quit, "a detach key stopped the kernel");
            assert_eq!(app.detach, remote);
            assert_eq!(ctrl_a_hint(remote).contains("detach"), remote);
        }
        let owner = QUIT.iter().chain(TABLE);
        assert!(owner.clone().all(|b| !b.does.contains("keeps running")));
        assert!(owner.clone().all(|b| !b.does.contains("detach")));
    }

    #[test]
    fn the_table_documents_the_gestures_that_can_lose_work() {
        let all: String = [QUIT, DETACH, TABLE]
            .iter()
            .flat_map(|t| t.iter())
            .map(|b| format!("{} {}", b.keys, b.does))
            .collect();
        assert!(all.contains("Ctrl-C"), "quitting must be documented");
        assert!(all.contains("detach"), "so must detaching");
        assert!(all.contains("mouse"), "and the copy-breaking toggle");
    }

    /// The palettes offer what the typed part names: the agents that can be called, by any
    /// part of their id in any case, and the verbs the selected agent's own reflect lists.
    #[test]
    fn the_palettes_offer_the_agents_and_the_verbs_the_query_names() {
        let mut app = crate::ui::frame::tests::app();
        // a node with no handler can be shown (a root) but never called
        app.tree.as_mut().unwrap().handler_module = None;
        app.reflow();
        assert!(app.trows.iter().any(|r| r.id == "kernel"));
        assert_eq!(
            agent_options(&app, ""),
            ["sidebar", "kernels", "agents", "files"]
        );
        assert_eq!(agent_options(&app, "ERNE"), ["kernels"]);
        assert!(agent_options(&app, "nobody").is_empty());

        app.sel = app.trows.iter().position(|r| r.id == "files").unwrap();
        assert!(verb_options(&app, "").is_empty(), "its reflect is not read");
        app.reflects.insert(
            "files".into(),
            serde_json::json!({"verbs": {"read": "a", "list": "b", "Rename": "c"}}),
        );
        assert_eq!(verb_options(&app, ""), ["read", "list", "Rename"]);
        assert_eq!(verb_options(&app, "RE"), ["read", "Rename"]);
        app.sel = 1;
        assert!(verb_options(&app, "").is_empty(), "another agent's verbs");
        app.trows.clear();
        assert!(verb_options(&app, "").is_empty(), "nobody selected");
    }

    #[test]
    fn the_composers_hint_says_what_an_enter_would_do() {
        let mut app = crate::ui::frame::tests::app();
        app.reflow();
        assert!(composer_hint(&app).contains("nothing can be sent"));
        app.link = Link::Up;
        assert!(composer_hint(&app).starts_with("Enter sends"));
        let to = app.selected().cloned().unwrap();
        let task = |verb: &str| {
            serde_json::from_value(serde_json::json!({"id": 1, "agent": to, "verb": verb})).unwrap()
        };
        app.tasks = vec![task("read_loop")];
        assert!(
            composer_hint(&app).starts_with("Enter sends"),
            "no work of its own"
        );
        app.tasks = vec![task("send")];
        assert!(composer_hint(&app).contains("QUEUED behind it"));
        app.composer.insert_str("/q later");
        assert!(
            composer_hint(&app).starts_with("Enter sends"),
            "the person said so themselves"
        );
        app.composer.mode = Mode::Locked;
        assert!(composer_hint(&app).starts_with("acts are unavailable"));
    }

    /// Two quick Ctrl-C end the shell in the kernel's own terminal; in an attached one they
    /// only detach it. A slow second one ends neither: it is said again.
    #[test]
    fn a_second_quick_ctrl_c_quits_the_owner_and_detaches_a_thin_client() {
        let c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        for remote in [false, true] {
            let mut app = App::new();
            app.remote = remote;
            let first = std::time::Instant::now();
            let quick = std::time::Duration::from_millis(1);
            let slow = std::time::Duration::from_secs(60);
            assert!(quit_gesture(&mut app, c, first));
            assert!(quit_gesture(&mut app, c, first + slow));
            assert!(!app.quit && !app.detach, "remote {remote}: warned only");
            let says = if remote { "to detach" } else { "to quit" };
            assert!(app.notes[0].contains(says), "{:?}", app.notes);
            assert!(quit_gesture(&mut app, c, first + slow + quick));
            assert_eq!((app.quit, app.detach), (!remote, remote));
        }
    }
}
