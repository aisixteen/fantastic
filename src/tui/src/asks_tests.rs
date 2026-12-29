use super::*;
use crate::app::Link;
use crate::ev::{Cmd, Ev, Got, LinkEv};
use crossterm::event::Event;
use fantastic_host::model::TreeNode;
use ratatui::layout::Rect;

/// The chat's own view, as its bundle ships it.
const VIEW: &str =
    include_str!("../../lib/rust/crates/bundles/fantastic-ai-core/src/chat_ratatui.json");

fn node(id: &str, children: Vec<TreeNode>) -> TreeNode {
    TreeNode {
        id: id.into(),
        parent_id: None,
        handler_module: Some("x.tools".into()),
        display_name: None,
        description: None,
        children,
    }
}

/// A shell on chats `ids`, the first selected, the input with the keyboard.
fn shell(ids: &[&str]) -> App {
    let mut app = App::new();
    app.link = Link::Up;
    let sidebar = TreeNode {
        handler_module: Some(fantastic_sidebar::HANDLER_MODULE.into()),
        ..node(
            "sidebar",
            vec![TreeNode {
                handler_module: Some(fantastic_agents::HANDLER_MODULE.into()),
                ..node("agents", vec![])
            }],
        )
    };
    let mut all = vec![sidebar];
    all.extend(ids.iter().map(|id| node(id, vec![])));
    app.tree = Some(node("root", all));
    for id in ids {
        app.apply(Ev::Got(Got::Renderer {
            agent: (*id).into(),
            ratatui: Some(VIEW.into()),
        }));
    }
    app.reflow();
    assert!(app.reveal(&ids[0].into()));
    app.focus = Focus::Composer;
    app.composer_follows();
    app
}

fn press(app: &mut App, code: K) {
    app.apply(Ev::Term(Event::Key(KeyEvent::new(
        code,
        KeyModifiers::NONE,
    ))));
}

fn ctrl_n(app: &mut App) {
    let k = KeyEvent::new(K::Char('n'), KeyModifiers::CONTROL);
    app.apply(Ev::Term(Event::Key(k)));
}

fn type_in(app: &mut App, text: &str) {
    text.chars().for_each(|c| press(app, K::Char(c)));
}

/// What the chats hold open: `(re, asker, text, options)`.
fn open(app: &mut App, all: &[(i64, &str, &str, &[&str])]) {
    let all = all
        .iter()
        .map(|(re, asker, text, options)| {
            json!({"re": re, "asker": asker, "text": text, "options": options})
        })
        .collect();
    app.apply(Ev::Got(Got::Asked(all)));
}

/// The row a chat's own question is stored in, `(re, text)` each.
fn asked(chat: &str, all: &[(i64, &str)]) -> Value {
    let blocks: Vec<String> = all
        .iter()
        .map(|(re, text)| {
            let q = json!({"accepted": true, "re": re, "text": text, "kind": "text"});
            format!("[reply to {re} · {chat} inquiry] {q}")
        })
        .collect();
    json!({"id": all[0].0 + 1000, "role": "user", "content": blocks.join("\n\n"),
           "attributes": {"source": chat}})
}

fn from(who: &str, re: Option<i64>, text: &str) -> Value {
    let re = re.map_or(String::new(), |r| format!(" · re {r}"));
    json!({"id": 1, "role": "user", "content": format!("[from {who}{re}]\n{text}"),
           "attributes": {"source": who}})
}

fn said(text: &str) -> Value {
    json!({"id": 1, "role": "assistant", "content": text})
}

/// The open view of the selected chat read its rows.
fn rows(app: &mut App, rows: &[Value]) {
    let chat = app.selected().cloned().unwrap();
    let mut p = app.panels.remove(&chat).unwrap();
    let mut out = Vec::new();
    // its reads go one at a time: the rows, then the status
    p.on_event(&json!({"type": "row"}), &mut out);
    for _ in 0..4 {
        let next = out.pop();
        out.clear();
        let reply = match next {
            Some(Cmd::Send { payload, .. }) if payload["type"] == "status" => {
                json!({"generating": false})
            }
            _ => json!({"rows": rows, "next": null, "total": rows.len()}),
        };
        p.on_reply(&reply, &mut out);
        if out.is_empty() {
            break;
        }
    }
    app.panels.insert(chat, p);
}

fn screen(app: &mut App, w: u16, h: u16) -> String {
    let area = Rect::new(0, 0, w, h);
    crate::ui::frame::layout(app, area, true);
    let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
    let buf = t
        .draw(|f| crate::ui::frame::draw(f, app))
        .unwrap()
        .buffer
        .clone();
    let line = |y| (0..w).map(|x| buf[(x, y)].symbol()).collect::<String>();
    (0..h).map(line).collect::<Vec<_>>().join("\n")
}

/// The messages sent since the last look: to whom, the text, the question answered.
fn sent(app: &mut App) -> Vec<(String, String, Option<i64>)> {
    let mut all = Vec::new();
    for c in app.drain_cmds() {
        if let Cmd::Send {
            target, payload, ..
        } = c
        {
            if payload["type"] == "send" {
                let text = payload["text"].as_str().unwrap().to_string();
                all.push((target, text, payload["re"].as_i64()));
            }
        }
    }
    all
}

fn at(app: &App) -> Option<(String, i64)> {
    app.asks.at.clone()
}

const COLOURS: &[&str] = &["red", "blue"];

/// The questions stand where they were asked: a run of them is one block, another's message
/// ends the run, what else a row answers stays a row. A run shows one question at a time.
#[test]
fn questions_are_drawn_where_they_were_asked_a_run_of_them_as_one_block() {
    let mut app = shell(&["lead", "worker"]);
    open(
        &mut app,
        &[
            (7, "lead", "which colour?", COLOURS),
            (8, "lead", "whose name?", &[]),
            (9, "lead", "how many?", &[]),
            (12, "lead", "and now?", &[]),
        ],
    );
    let mut mixed = asked("lead", &[(7, "which colour?"), (8, "whose name?")]);
    let text = format!(
        "[reply to 6 · files read] a file\n\n{}",
        mixed["content"].as_str().unwrap()
    );
    mixed["content"] = json!(text);
    rows(
        &mut app,
        &[
            from("tui", None, "paint it"),
            mixed,
            said("one more thing"),
            asked("lead", &[(9, "how many?")]),
            from("tui", None, "a plain message"),
            asked("lead", &[(12, "and now?")]),
        ],
    );
    let s = screen(&mut app, 120, 34);
    let find = |t: &str| s.find(t).unwrap_or_else(|| panic!("{t}: {s}"));
    let order = [
        "paint it",
        "a file",
        "?  1 of 3 · which colour?",
        "   1 red",
        "   2 blue",
        "   › type an answer",
        "one more thing",
        "a plain message",
        "?  and now?",
        "1 of 4 questions here · Ctrl-N answer",
    ];
    for pair in order.windows(2) {
        assert!(find(pair[0]) < find(pair[1]), "{pair:?}: {s}");
    }
    assert!(!s.contains("whose name?") && !s.contains("accepted"), "{s}");
    assert!(s.contains("lead  ? 4") && !s.contains("worker  ?"), "{s}");
}

/// `n` steps through the block; an option is picked by its number, the person's own words go
/// into the question's own field. Each answer carries its question's `re` and folds it.
#[test]
fn a_block_is_stepped_through_and_each_answer_folds_its_question() {
    let mut app = shell(&["lead"]);
    let all: &[(i64, &str, &str, &[&str])] = &[
        (7, "lead", "which colour?", COLOURS),
        (8, "lead", "whose name?", &[]),
        (9, "lead", "how many?", &[]),
    ];
    open(&mut app, all);
    let q = asked(
        "lead",
        &[(7, "which colour?"), (8, "whose name?"), (9, "how many?")],
    );
    rows(&mut app, std::slice::from_ref(&q));
    ctrl_n(&mut app);
    let s = screen(&mut app, 120, 30);
    assert!(s.contains("▸  1 of 3 · which colour?"), "{s}");
    assert!(s.contains("1 of 3 questions here · 1-9 pick"), "{s}");
    press(&mut app, K::Char('3'));
    assert_eq!(sent(&mut app), [], "there is no third answer");
    press(&mut app, K::Char('2'));
    // the key again: the next question is not this one's to answer
    press(&mut app, K::Char('2'));
    assert_eq!(sent(&mut app), [("lead".into(), "blue".into(), Some(7))]);
    let s = screen(&mut app, 120, 30);
    assert!(s.contains("✓  which colour? → blue"), "{s}");
    assert!(s.contains("?  1 of 2 · whose name?"), "{s}");
    assert!(s.contains("2 more here, 2 in all · n next"), "{s}");
    press(&mut app, K::Char('n'));
    press(&mut app, K::Enter);
    type_in(&mut app, "nina R? q2");
    let s = screen(&mut app, 120, 30);
    assert!(s.contains("› nina R? q2▏") && !app.help, "{s}");
    press(&mut app, K::Enter);
    let got = sent(&mut app);
    assert_eq!(got, [("lead".into(), "nina R? q2".into(), Some(8))]);
    // the last one, gone past and come back to
    press(&mut app, K::Char('n'));
    press(&mut app, K::Char('n'));
    assert_eq!(at(&app), Some(("lead".into(), 9)));
    press(&mut app, K::Enter);
    press(&mut app, K::Enter);
    assert_eq!(sent(&mut app), [], "an empty field sends nothing");
    type_in(&mut app, "3");
    press(&mut app, K::Enter);
    assert_eq!(sent(&mut app), [("lead".into(), "3".into(), Some(9))]);
    assert_eq!(app.focus, Focus::Composer, "nothing is open any more");
    // a read taken before the answers landed opens none of them again
    open(&mut app, all);
    assert_eq!(app.asks.open, []);
    assert_eq!(app.asks_line(), None);
    // a refused act: the answer may not have been taken, so the chats are asked again
    app.asks_refused();
    app.pump();
    assert!(app.drain_cmds().iter().any(|c| matches!(c, Cmd::Asked)));
}

/// 100 questions of 10 agents: Ctrl-N opens this chat's first, `n` goes through its own, then
/// to the chat that waits longest, and each one is met once.
#[test]
fn a_hundred_questions_of_ten_agents_are_met_once_each_the_longest_waiting_first() {
    let ids: Vec<String> = (0..10).map(|i| format!("ai{i}")).collect();
    let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
    let mut app = shell(&ids);
    assert!(app.reveal(&"ai4".into()));
    // agent 9 asked first, agent 0 last; each asks its ten in a row or between the others'
    let res = |a: i64| (0..10).map(move |k| 100 * k + (10 - a));
    let mut all: Vec<(i64, &str, &str, &[&str])> = Vec::new();
    for a in 0..10 {
        all.extend(res(a).map(|re| (re, ids[usize::try_from(a).unwrap()], "why?", COLOURS)));
    }
    open(&mut app, &all);
    let s = screen(&mut app, 120, 34);
    assert!(s.contains("1 of 10 questions here"), "{s}");
    for id in &ids {
        assert!(s.contains(&format!("{id}  ? 10")), "{id}: {s}");
    }
    let mut want = Vec::new();
    for a in [4, 9, 8, 7, 6, 5, 3, 2, 1, 0] {
        want.extend(res(a).map(|re| (format!("ai{a}"), re)));
    }
    let mut met = Vec::new();
    ctrl_n(&mut app);
    for i in 0..100 {
        met.push(at(&app).unwrap());
        assert_eq!(app.selected(), Some(&met[i].0), "its chat is open");
        // every other one is answered, the rest are gone past
        if i % 2 == 0 {
            press(&mut app, K::Char('1'));
        }
        press(&mut app, K::Char('n'));
    }
    assert_eq!(met, want);
    let got = sent(&mut app);
    assert_eq!(got.len(), 50);
    for ((chat, text, re), (asker, asked)) in got.iter().zip(want.iter().step_by(2)) {
        assert_eq!((chat, text.as_str(), *re), (asker, "red", Some(*asked)));
    }
    // the round is over: the ones gone past, the longest waiting chat first
    assert_eq!(app.asks.open.len(), 50);
    assert_eq!(at(&app), Some(("ai9".into(), 101)));
}

/// A question that comes while the person types raises the counts, and nothing else: the
/// focus, the line, the row they scrolled to and the message's plainness stay.
#[test]
fn a_question_that_comes_while_the_person_types_moves_nothing() {
    let mut app = shell(&["lead", "worker"]);
    let log: Vec<Value> = (0..40).map(|i| said(&format!("line {i}."))).collect();
    rows(&mut app, &log);
    screen(&mut app, 120, 30);
    app.focus = Focus::Panel;
    for _ in 0..30 {
        press(&mut app, K::Up);
    }
    app.focus = Focus::Composer;
    type_in(&mut app, "1 half a th");
    let before = screen(&mut app, 120, 30);
    assert!(
        before.contains("line 9.") && !before.contains("line 39."),
        "{before}"
    );

    open(
        &mut app,
        &[
            (7, "lead", "which colour?", COLOURS),
            (8, "worker", "why?", &[]),
        ],
    );
    let mut more = log;
    more.push(asked("lead", &[(7, "which colour?")]));
    rows(&mut app, &more);
    let s = screen(&mut app, 120, 30);
    assert!(s.contains("line 9.") && !s.contains("which colour?"), "{s}");
    assert!(s.contains("lead  ? 1") && s.contains("worker  ? 1"), "{s}");
    assert!(
        s.contains("1 of 1 questions here"),
        "scrolled back too: {s}"
    );
    assert_eq!(app.focus, Focus::Composer);
    type_in(&mut app, "ought");
    press(&mut app, K::Enter);
    let got = sent(&mut app);
    assert_eq!(got, [("lead".into(), "1 half a thought".into(), None)]);
    assert_eq!(app.asks.open.len(), 2, "a plain message answers none");

    // the line waits while the person goes to a question of another chat, and is there after
    type_in(&mut app, "wait");
    ctrl_n(&mut app);
    let s = screen(&mut app, 120, 30);
    assert!(s.contains("▸  which colour?"), "scrolled to it: {s}");
    press(&mut app, K::Char('n'));
    screen(&mut app, 120, 30);
    assert_eq!(app.selected().map(String::as_str), Some("worker"));
    press(&mut app, K::Esc);
    assert_eq!(
        (app.focus, app.composer.text.as_str()),
        (Focus::Composer, "")
    );
    app.reveal(&"lead".into());
    screen(&mut app, 120, 30);
    assert_eq!(app.composer.text, "wait");
}

/// The page answered first: the question folds with the page's answer. What was being typed
/// for it here is sent to nobody, the letters that still come go into the same field, and the
/// line is kept.
#[test]
fn a_question_answered_elsewhere_folds_and_is_not_answered_again() {
    let mut app = shell(&["lead"]);
    open(
        &mut app,
        &[
            (7, "lead", "which colour?", COLOURS),
            (8, "lead", "why?", COLOURS),
        ],
    );
    let mut log = vec![asked("lead", &[(7, "which colour?"), (8, "why?")])];
    rows(&mut app, &log);
    ctrl_n(&mut app);
    press(&mut app, K::Enter);
    type_in(&mut app, "light gr");
    log.push(from("user", Some(7), "deep\nblue"));
    rows(&mut app, &log);
    open(&mut app, &[(8, "lead", "why?", COLOURS)]);
    let s = screen(&mut app, 120, 30);
    assert!(s.contains("✓  which colour? → deep blue"), "{s}");
    assert!(
        s.contains("?  why?") && s.contains("this question is closed"),
        "{s}"
    );
    type_in(&mut app, "een n1");
    press(&mut app, K::Enter);
    assert_eq!(sent(&mut app), []);
    assert!(app
        .notes
        .last()
        .unwrap()
        .contains("closed before your answer"));
    press(&mut app, K::Char('1'));
    assert_eq!(sent(&mut app), [], "at no open question");
    press(&mut app, K::Esc);
    press(&mut app, K::Up);
    assert_eq!(app.composer.text, "light green n1");
}

/// A question withdrawn (its chat went back to before it) leaves the chat, the line and the
/// list; one whose row was read before the open ones shows no raw text meanwhile.
#[test]
fn a_withdrawn_question_is_gone() {
    let mut app = shell(&["lead"]);
    let log = [said("hm."), asked("lead", &[(7, "which colour?")])];
    rows(&mut app, &log);
    let s = screen(&mut app, 120, 30);
    assert!(
        !s.contains("which colour?") && !s.contains("accepted"),
        "{s}"
    );
    open(&mut app, &[(7, "lead", "which colour?", COLOURS)]);
    assert!(screen(&mut app, 120, 30).contains("?  which colour?"));
    ctrl_n(&mut app);
    open(&mut app, &[]);
    rows(&mut app, &log[..1]);
    let s = screen(&mut app, 120, 30);
    assert!(
        !s.contains("which colour?") && !s.contains("question"),
        "{s}"
    );
    assert!(!s.contains("lead  ?"), "{s}");
    assert_eq!(app.focus, Focus::Composer);
    ctrl_n(&mut app);
    assert!(app.notes.last().unwrap().contains("no agent asks"));
}

/// What is open is read with the tree and when a chat says one opened or closed, one read at a
/// time: an event during a read has them read again.
#[test]
fn a_question_event_has_the_open_ones_read_again() {
    let reads = |app: &mut App| {
        app.pump();
        let cmds = app.drain_cmds();
        cmds.iter().filter(|c| matches!(c, Cmd::Asked)).count()
    };
    let event = |app: &mut App, kind: &str| {
        app.apply(Ev::Link(LinkEv::AgentEvent {
            agent: "lead".into(),
            payload: json!({"type": kind, "re": 4}),
        }));
    };
    let mut app = shell(&["lead"]);
    assert_eq!(reads(&mut app), 1, "with the first tree");
    event(&mut app, fantastic_ai::asked::OPENED);
    assert_eq!(reads(&mut app), 0, "one is out");
    open(&mut app, &[]);
    assert_eq!(reads(&mut app), 1);
    open(&mut app, &[(4, "lead", "why?", &[])]);
    event(&mut app, "status");
    assert_eq!(reads(&mut app), 0, "nothing said of a question");
    event(&mut app, fantastic_ai::asked::CLOSED);
    assert_eq!(reads(&mut app), 1);
}

/// The chats' questions as the kernel gives them: by age, a confirm with yes and no.
#[test]
fn the_open_questions_are_read_by_age_with_their_answers() {
    let all = read(&[
        json!({"re": 9, "asker": "b", "text": "go on?", "kind": "confirm"}),
        json!({"re": 4, "asker": "a", "text": "which?", "options": ["x", "y"]}),
        json!({"asker": "a", "text": "no re: nothing could answer it"}),
    ]);
    let got: Vec<_> = all.iter().map(|a| (a.re, a.options.join(" "))).collect();
    assert_eq!(got, [(4, "x y".to_string()), (9, "yes no".to_string())]);
}

/// Every letter is text in the field, a paste too; Ctrl-U clears it, Esc keeps it for its
/// question, and Tab leaves the questions.
#[test]
fn the_answer_field_is_a_text_field() {
    let mut app = shell(&["lead"]);
    open(&mut app, &[(7, "lead", "a?", &[]), (8, "lead", "b?", &[])]);
    rows(&mut app, &[asked("lead", &[(7, "a?"), (8, "b?")])]);
    ctrl_n(&mut app);
    press(&mut app, K::Enter);
    type_in(&mut app, "x");
    let clear = KeyEvent::new(K::Char('u'), KeyModifiers::CONTROL);
    app.apply(Ev::Term(Event::Key(clear)));
    app.apply(Ev::Term(Event::Paste("two\nlines".into())));
    press(&mut app, K::Backspace);
    ctrl_n(&mut app);
    assert_eq!(at(&app), Some(("lead".into(), 8)));
    press(&mut app, K::Char('n'));
    let s = screen(&mut app, 120, 30);
    assert!(
        s.contains("▸  1 of 2 · a?") && s.contains("› twoline"),
        "{s}"
    );
    press(&mut app, K::Tab);
    assert_eq!(app.focus, Focus::Composer);
}
