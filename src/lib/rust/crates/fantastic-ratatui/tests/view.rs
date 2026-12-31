//! The ratatui view: parse refusals, every widget drawn into a Buffer, style_of, `$row`, `$watcher`, `append`.

use fantastic_ratatui::{
    draw, fill_client, fill_row, fill_watcher, parse, Call, Replies, ViewState,
};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Color;
use serde_json::json;

const VIEW: &str = r#"{
  "layout": {"direction": "Vertical", "constraints": [{"Length": 5}, {"Length": 4}, {"Length": 4}, {"Length": 3}]},
  "blocks": [
    {"id": "jobs", "widget": "table", "title": "Jobs", "read": {"verb": "list"}, "rows": "jobs",
     "columns": [{"label": "target", "path": "target", "width": {"Fill": 1}},
                 {"label": "every", "path": "interval_s", "width": {"Length": 6}}],
     "enter": {"verb": "history", "args": {"job_id": "$row.id"}, "into": "last"}},
    {"id": "last", "widget": "paragraph", "title": "Last",
     "read": {"verb": "history", "args": {"limit": 20}},
     "lines": [[{"path": "history.0.ok", "style_of": {"true": {"fg": "Green"}, "false": {"fg": "Red"}}},
                {"text": "  "}, {"path": "history.0.result"}]]},
    {"id": "names", "widget": "list", "title": "Names", "items": "names", "item": [{"text": "- "}, {"path": "n"}]},
    {"id": "load", "widget": "gauge", "title": "Load", "value": "used", "max": "total", "label": [{"path": "used"}, {"text": "/"}, {"path": "total"}]}
  ],
  "on": {"*": ["jobs", "last"]},
  "subscribe": {"verb": "watch", "args": {"watcher": "$watcher"}}
}"#;

fn rows(buf: &Buffer) -> Vec<String> {
    (0..buf.area.height)
        .map(|y| {
            (0..buf.area.width)
                .map(|x| buf[(x, y)].symbol().to_string())
                .collect::<String>()
        })
        .collect()
}

fn replies() -> Replies {
    let mut r = Replies::new();
    r.insert("jobs".into(), json!({"jobs": [{"id": "j1", "target": "a1", "interval_s": 30}, {"id": "j2", "target": "a2", "interval_s": 60}]}));
    r.insert(
        "last".into(),
        json!({"history": [{"ok": true, "result": "done"}]}),
    );
    r.insert("names".into(), json!({"names": [{"n": "x"}, {"n": "y"}]}));
    r.insert("load".into(), json!({"used": 1, "total": 4}));
    r
}

#[test]
fn every_widget_kind_draws_into_a_buffer() {
    let view = parse(VIEW).unwrap();
    let area = Rect::new(0, 0, 30, 16);
    let mut buf = Buffer::empty(area);
    draw(&view, &replies(), &mut ViewState::default(), area, &mut buf);
    let text = rows(&buf).join("\n");
    for want in [
        "Jobs",
        "target",
        "every",
        "a1",
        "a2",
        "30",
        "60",
        "Last",
        "true  done",
        "Names",
        "- x",
        "- y",
        "Load",
        "1/4",
    ] {
        assert!(text.contains(want), "{want} missing in:\n{text}");
    }
}

#[test]
fn style_of_colours_a_span_by_its_value_text() {
    let view = parse(VIEW).unwrap();
    let area = Rect::new(0, 0, 30, 16);
    let mut buf = Buffer::empty(area);
    draw(&view, &replies(), &mut ViewState::default(), area, &mut buf);
    let y = rows(&buf)
        .iter()
        .position(|r| r.contains("true  done"))
        .unwrap() as u16;
    let x = rows(&buf)[y as usize].find("true").unwrap() as u16;
    assert_eq!(buf[(x, y)].fg, Color::Green);
    let mut r = replies();
    r.insert(
        "last".into(),
        json!({"history": [{"ok": false, "result": "x"}]}),
    );
    let mut buf = Buffer::empty(area);
    draw(&view, &r, &mut ViewState::default(), area, &mut buf);
    assert_eq!(buf[(x, y)].fg, Color::Red);
}

/// A span with `without` is drawn only where its path holds nothing: a missing or null value.
#[test]
fn a_span_without_a_value_is_drawn_only_where_the_row_holds_none() {
    let view = parse(
        r#"{"layout": {"direction": "Vertical", "constraints": [{"Fill": 1}]},
            "blocks": [{"id": "l", "widget": "list", "items": "l",
                        "item": [{"path": "by", "without": "kind"}, {"text": ": ", "without": "kind"}, {"path": "n"}]}]}"#,
    )
    .unwrap();
    let mut r = Replies::new();
    r.insert(
        "l".into(),
        json!({"l": [{"by": "a1", "n": "x"}, {"by": "a1", "kind": "note", "n": "y"}, {"by": "a2", "kind": null, "n": "z"}]}),
    );
    let lines = fantastic_ratatui::render_lines(&view, &r, 12, 5);
    let drawn: Vec<&str> = lines[1..4]
        .iter()
        .map(|l| l.trim_matches(|c: char| !c.is_ascii() || c == ' '))
        .collect();
    assert_eq!(drawn, ["a1: x", "y", "a2: z"]);
}

#[test]
fn a_selection_is_kept_and_its_row_fills_the_enter_args() {
    let view = parse(VIEW).unwrap();
    let mut state = ViewState::default();
    state.move_selection("jobs", 1, 2);
    state.move_selection("jobs", 5, 2);
    assert_eq!(state.selected("jobs"), Some(1));
    let jobs = view.block("jobs").unwrap();
    let row = state.selected_row(jobs, &replies()).unwrap().clone();
    let enter = jobs.enter.as_ref().unwrap();
    let args = fill_row(&serde_json::Value::Object(enter.args.clone()), &row);
    assert_eq!(args, json!({"job_id": "j2"}));
    assert_eq!(enter.into.as_deref(), Some("last"));
}

#[test]
fn fill_row_keeps_types_and_fill_watcher_fills_only_the_watcher() {
    let row = json!({"id": 7, "a": {"b": [1, 2]}});
    assert_eq!(
        fill_row(
            &json!({"n": "$row.id", "xs": ["$row.a.b.1", "keep"], "m": null}),
            &row
        ),
        json!({"n": 7, "xs": [2, "keep"], "m": null})
    );
    assert_eq!(
        fill_row(&json!({"n": "$row.nope"}), &row),
        json!({"n": null})
    );
    let view = parse(VIEW).unwrap();
    let sub = view.subscribe.unwrap();
    assert_eq!(
        fill_watcher(&serde_json::Value::Object(sub.args), "w1"),
        json!({"watcher": "w1"})
    );
    assert_eq!(
        fill_watcher(&json!({"a": "$row.x"}), "w1"),
        json!({"a": "$row.x"})
    );
}

/// `$client` is filled wherever it stands alone, at any depth; a text that only holds it,
/// and the names the other fills take, stay as they are.
#[test]
fn fill_client_fills_only_the_exact_client_word() {
    assert_eq!(
        fill_client(
            &json!({"client_id": "$client", "to": ["$client", {"id": "$client"}], "n": 7,
                    "text": "for $client", "near": "$clients", "w": "$watcher", "r": "$row.id"}),
            "me"
        ),
        json!({"client_id": "me", "to": ["me", {"id": "me"}], "n": 7,
               "text": "for $client", "near": "$clients", "w": "$watcher", "r": "$row.id"})
    );
}

/// What a call sends: its arguments and `type`, its verb. The watcher is filled when one is
/// given and left as written when none is; an argument named `type` never replaces the verb.
#[test]
fn a_calls_payload_is_its_args_and_its_verb_with_the_watcher_filled() {
    let view = parse(VIEW).unwrap();
    let watch = view.subscribe.as_ref().unwrap();
    assert_eq!(
        watch.payload(Some("w1")),
        json!({"type": "watch", "watcher": "w1"})
    );
    assert_eq!(
        watch.payload(None),
        json!({"type": "watch", "watcher": "$watcher"})
    );
    let read = view.block("last").unwrap().read.as_ref().unwrap();
    assert_eq!(
        read.payload(Some("w1")),
        json!({"type": "history", "limit": 20})
    );
    let bare: Call = serde_json::from_value(json!({"verb": "list"})).unwrap();
    assert_eq!(bare.payload(None), json!({"type": "list"}));
    let named: Call =
        serde_json::from_value(json!({"verb": "list", "args": {"type": "stop"}})).unwrap();
    assert_eq!(named.payload(None), json!({"type": "list"}));
}

#[test]
fn a_table_of_fields_and_an_input_paragraph_draw() {
    let view = parse(r#"{"layout": {"direction": "Horizontal", "constraints": [{"Fill": 1}, {"Fill": 1}]}, "blocks": [
        {"id": "kv", "widget": "table", "fields": [{"label": "default", "path": "default"}]},
        {"id": "q", "widget": "paragraph", "title": "Search", "input": {"verb": "search", "arg": "q"}}]}"#).unwrap();
    let mut r = Replies::new();
    r.insert("kv".into(), json!({"default": "m1"}));
    let mut state = ViewState::default();
    state.set_input("q", "abc");
    let area = Rect::new(0, 0, 80, 4);
    let mut buf = Buffer::empty(area);
    draw(&view, &r, &mut state, area, &mut buf);
    let text = rows(&buf).join("\n");
    assert!(
        text.contains("default") && text.contains("m1") && text.contains("abc"),
        "{text}"
    );
    state.focus_next(&view);
    assert_eq!(state.focus, 1);
    state.focus_next(&view);
    state.focus_prev(&view);
    assert_eq!(state.focus, 1);
}

#[test]
fn a_gauge_with_a_ratio_path_fills_that_share() {
    let view = parse(
        r#"{"layout": {"direction": "Vertical", "constraints": [{"Length": 3}]}, "blocks": [
        {"id": "g", "widget": "gauge", "ratio": "r"}]}"#,
    )
    .unwrap();
    let mut r = Replies::new();
    r.insert("g".into(), json!({"r": 0.5}));
    let area = Rect::new(0, 0, 22, 3);
    let mut buf = Buffer::empty(area);
    draw(&view, &r, &mut ViewState::default(), area, &mut buf);
    assert!(rows(&buf)[1].contains("50%"), "{:?}", rows(&buf));
}

#[test]
fn a_bad_view_is_refused_with_a_sentence() {
    let cases = [
        (
            VIEW.replace("\"title\": \"Jobs\"", "\"colour\": 1"),
            "colour",
        ),
        (
            VIEW.replace("\"id\": \"last\"", "\"id\": \"jobs\""),
            "twice",
        ),
        (VIEW.replace(", {\"Length\": 3}]", "]"), "constraints"),
        (VIEW.replace("[\"jobs\", \"last\"]", "[\"nope\"]"), "nope"),
        (
            VIEW.replace("\"into\": \"last\"", "\"into\": \"nope\""),
            "enter.into",
        ),
        (
            VIEW.replace("\"widget\": \"gauge\"", "\"widget\": \"list\""),
            "needs `items`",
        ),
        (
            VIEW.replace("{\"text\": \"/\"}", "{\"text\": \"/\", \"path\": \"p\"}"),
            "exactly one",
        ),
        (
            VIEW.replace("\"widget\": \"table\"", "\"widget\": \"sparkline\""),
            "sparkline",
        ),
        (
            VIEW.replace(
                "\"value\": \"used\", ",
                "\"ratio\": \"r\", \"value\": \"used\", ",
            ),
            "needs `ratio` alone",
        ),
        (
            VIEW.replace("\"value\": \"used\", ", ""),
            "needs `ratio` alone",
        ),
        (
            VIEW.replace("\"max\": \"total\", ", "\"ratio\": \"r\", "),
            "needs `ratio` alone",
        ),
        (
            VIEW.replace(
                "[{\"path\": \"used\"}",
                "[{\"path\": \"used\", \"style\": {\"fg\": \"Red\"}}",
            ),
            "label span takes no",
        ),
        ("not json".into(), "ratatui view"),
    ];
    for (src, want) in cases {
        let err = parse(&src).expect_err(want);
        assert!(err.contains(want), "{want} not in: {err}");
    }
}

#[test]
fn a_refusal_draws_in_the_area() {
    let area = Rect::new(0, 0, 30, 3);
    let mut buf = Buffer::empty(area);
    fantastic_ratatui::draw_refusal("block `x` is bad", area, &mut buf);
    assert!(rows(&buf).join("\n").contains("block `x` is bad"));
}

#[test]
fn an_input_into_names_a_block_that_exists() {
    let src = |into: &str| {
        format!(
            r#"{{"layout": {{"direction": "Vertical", "constraints": [{{"Fill": 1}}, {{"Length": 3}}]}}, "blocks": [
        {{"id": "hits", "widget": "list", "items": "matches", "item": [{{"path": "id"}}]}},
        {{"id": "q", "widget": "paragraph", "input": {{"verb": "search", "arg": "query", "into": "{into}"}}}}]}}"#
        )
    };
    let view = parse(&src("hits")).unwrap();
    assert_eq!(
        view.block("q")
            .unwrap()
            .input
            .as_ref()
            .unwrap()
            .into
            .as_deref(),
        Some("hits")
    );
    let err = parse(&src("nope")).expect_err("a missing block");
    assert!(err.contains("input.into"), "{err}");
}

#[test]
fn a_line_break_is_a_new_line_in_a_list_and_a_space_in_a_table_cell() {
    let view = parse(r#"{"layout": {"direction": "Vertical", "constraints": [{"Length": 3}, {"Length": 4}]}, "blocks": [
        {"id": "l", "widget": "list", "items": "xs", "item": [{"path": "t"}]},
        {"id": "t", "widget": "table", "rows": "xs", "columns": [{"label": "t", "path": "t", "width": {"Fill": 1}}]}]}"#).unwrap();
    let mut r = Replies::new();
    r.insert("l".into(), json!({"xs": [{"t": "one\ntwo\tx"}]}));
    r.insert("t".into(), json!({"xs": [{"t": "up\r\ndown"}]}));
    let area = Rect::new(0, 0, 30, 7);
    let mut buf = Buffer::empty(area);
    draw(&view, &r, &mut ViewState::default(), area, &mut buf);
    let rows = rows(&buf);
    assert!(rows[1].starts_with("│two    x"), "the list's end: {rows:?}");
    assert!(rows.join("\n").contains("up down"), "{rows:?}");
}

fn names_view() -> fantastic_ratatui::RatatuiView {
    parse(
        r#"{"layout": {"direction": "Vertical", "constraints": [{"Length": 5}]},
      "blocks": [{"id": "names", "widget": "list", "items": "names", "item": [{"path": "n"}]}]}"#,
    )
    .unwrap()
}

fn names(n: usize) -> Replies {
    let mut r = Replies::new();
    r.insert(
        "names".into(),
        json!({"names": (0..n).map(|i| json!({"n": format!("row{i}")})).collect::<Vec<_>>()}),
    );
    r
}

fn drawn_names(
    view: &fantastic_ratatui::RatatuiView,
    r: &Replies,
    state: &mut ViewState,
) -> String {
    let area = Rect::new(0, 0, 12, 5);
    let mut buf = Buffer::empty(area);
    draw(view, r, state, area, &mut buf);
    rows(&buf).join("\n")
}

#[test]
fn a_list_starts_at_its_end_and_follows_new_rows_until_scrolled_up() {
    let view = names_view();
    let mut state = ViewState::default();
    let text = drawn_names(&view, &names(10), &mut state);
    assert!(
        text.contains("row9") && !text.contains("row0"),
        "starts at the end:\n{text}"
    );
    assert_eq!(state.selected("names"), Some(9));
    // a new row moves the window while the list follows
    let text = drawn_names(&view, &names(11), &mut state);
    assert!(text.contains("row10"), "follows:\n{text}");
    // scrolled up: new rows leave the window where it is
    state.move_selection("names", -1, 11);
    state.move_selection("names", -1, 11);
    assert_eq!(state.selected("names"), Some(8));
    let text = drawn_names(&view, &names(13), &mut state);
    assert_eq!(state.selected("names"), Some(8));
    assert!(!text.contains("row12"), "held:\n{text}");
    assert!(
        state.is_scrolled("names") && text.contains("↓ new"),
        "scrolled back: the down mark shows:\n{text}"
    );
    // scrolling back to the end resumes following
    state.move_selection("names", 99, 13);
    assert_eq!(state.selected("names"), Some(12));
    let text = drawn_names(&view, &names(15), &mut state);
    assert_eq!(state.selected("names"), Some(14));
    assert!(text.contains("row14"), "resumed:\n{text}");
    assert!(
        !state.is_scrolled("names") && !text.contains("↓"),
        "at the end: no mark:\n{text}"
    );
    // rows that shrink under a held selection keep it inside the rows
    state.move_selection("names", -3, 15);
    drawn_names(&view, &names(5), &mut state);
    assert_eq!(state.selected("names"), Some(4));
}

/// An item's text is drawn whole, wrapped at the list's width; one taller than the list is
/// read by moving the selection line by line.
#[test]
fn a_long_list_item_is_wrapped_and_scrolled_by_line() {
    let view = names_view();
    let mut r = Replies::new();
    let long = json!({"n": "first line\nabcdefghijKLM\nsecond\nlast"});
    r.insert("names".into(), json!({"names": [{"n": "row0"}, long]}));
    let mut state = ViewState::default();
    // inside the border ten cells by three lines: the end is on screen
    let text = drawn_names(&view, &r, &mut state);
    assert!(
        text.contains("KLM") && text.contains("second") && text.contains("last"),
        "{text}"
    );
    assert!(!state.is_scrolled("names"), "at the end");
    // up through the same item: its start is on screen, and it is still the one selected
    state.move_selection("names", -4, 2);
    let text = drawn_names(&view, &r, &mut state);
    assert!(
        text.contains("first line") && text.contains("abcdefghij"),
        "{text}"
    );
    assert_eq!(state.selected("names"), Some(1));
    // a new row leaves it there
    r.get_mut("names").unwrap()["names"]
        .as_array_mut()
        .unwrap()
        .push(json!({"n": "new"}));
    let text = drawn_names(&view, &r, &mut state);
    assert!(
        text.contains("first line") && text.contains("↓ new") && !text.contains("│new"),
        "{text}"
    );
    state.move_selection("names", -1, 3);
    assert_eq!(state.selected("names"), Some(0));
    state.move_selection("names", isize::MAX, 3);
    let text = drawn_names(&view, &r, &mut state);
    assert!(
        text.contains("│new") && !state.is_scrolled("names"),
        "{text}"
    );
}

const APPEND_VIEW: &str = r#"{"layout": {"direction": "Vertical", "constraints": [{"Length": 6}]},
  "blocks": [{"id": "live", "widget": "paragraph", "title": "Pass", "read": {"verb": "status"},
              "lines": [[{"text": "phase "}, {"path": "phase"}]],
              "append": {"event": "part_delta", "path": "text"}}],
  "on": {"part_start": ["live"]}}"#;

fn drawn_live(view: &fantastic_ratatui::RatatuiView, state: &mut ViewState) -> Vec<String> {
    let mut r = Replies::new();
    r.insert("live".into(), json!({"phase": "streaming"}));
    fantastic_ratatui::render_lines_in(view, &r, state, 20, 6)
}

#[test]
fn an_append_paragraph_draws_its_text_after_its_lines_and_keeps_the_end_in_view() {
    let view = parse(APPEND_VIEW).unwrap();
    let a = view.block("live").unwrap().append.as_ref().unwrap();
    assert_eq!((a.event.as_str(), a.path.as_str()), ("part_delta", "text"));
    let mut state = ViewState::default();
    state.append("live", "Hello, ");
    state.append("live", "world\nsecond\tline");
    assert_eq!(state.appended_text("live"), "Hello, world\nsecond\tline");
    let rows = drawn_live(&view, &mut state);
    // inside the border: the read line, then the appended text, a line break a new row,
    // a tab four spaces
    assert!(rows[1].contains("phase streaming"), "{rows:?}");
    assert!(rows[2].contains("Hello, world"), "{rows:?}");
    assert!(rows[3].contains("second    line"), "{rows:?}");
    // more rows than the block holds: the end stays drawn, the start scrolls off, and a
    // row wider than the block is cut at its width
    state.append("live", "\nthree\nfour\nfive\nsix-is-a-longer-row");
    let rows = drawn_live(&view, &mut state);
    let text = rows.join("\n");
    assert!(
        rows[1].contains("phase streaming"),
        "the read line stays: {rows:?}"
    );
    assert!(
        rows[2].contains("five")
            && rows[3].contains("six-is-a-longer-ro")
            && rows[4].trim_matches(['│', ' ']) == "w",
        "{rows:?}"
    );
    assert!(!text.contains("Hello") && !text.contains("four"), "{text}");
    // a control character never reaches a cell; emptied, nothing is appended
    state.clear_appended("live");
    state.append("live", "bell\u{7}\u{1b}[1m");
    assert!(drawn_live(&view, &mut state)[2].contains("bell[1m"));
    state.clear_appended("live");
    assert_eq!(state.appended_text("live"), "");
    assert!(drawn_live(&view, &mut state)[2]
        .trim_matches(['│', ' '])
        .is_empty());
}

#[test]
fn an_append_block_is_emptied_by_an_on_entry_and_never_by_its_own_event() {
    let cases = [
        (
            APPEND_VIEW.replace("\"on\": {\"part_start\": [\"live\"]}", "\"on\": {}"),
            "no `on` entry",
        ),
        (
            APPEND_VIEW.replace("\"part_start\": [\"live\"]", "\"part_delta\": [\"live\"]"),
            "on that same event",
        ),
        (
            APPEND_VIEW.replace(
                "\"part_start\": [\"live\"]",
                "\"part_start\": [\"live\"], \"*\": [\"live\"]",
            ),
            "on that same event",
        ),
        (
            APPEND_VIEW.replace(
                "\"path\": \"text\"}",
                "\"path\": \"text\", \"into\": \"live\"}",
            ),
            "into",
        ),
    ];
    for (src, want) in cases {
        let err = parse(&src).expect_err(want);
        assert!(err.contains(want), "{want} not in: {err}");
    }
    // a list holding `append` is refused, a paragraph of `append` alone parses
    let err = parse(r#"{"layout": {"direction": "Vertical", "constraints": [{"Length": 3}]}, "blocks": [
        {"id": "l", "widget": "list", "items": "xs", "item": [{"path": "t"}], "append": {"event": "e", "path": "t"}}],
        "on": {"x": ["l"]}}"#).expect_err("a list");
    assert!(err.contains("another widget"), "{err}");
    parse(r#"{"layout": {"direction": "Vertical", "constraints": [{"Length": 3}]}, "blocks": [
        {"id": "p", "widget": "paragraph", "append": {"event": "e", "path": "t"}}], "on": {"x": ["p"]}}"#).expect("append alone");
}

/// A BLOCK OF ONE ROW has no frame: its line takes the row. One of three rows has its frame.
#[test]
fn a_block_of_one_row_is_its_line_without_a_frame() {
    let view = parse(
        r#"{"layout": {"direction": "Vertical", "constraints": [{"Length": 1}, {"Length": 3}]},
            "blocks": [{"id": "one", "widget": "paragraph", "read": {"verb": "a"}, "lines": [[{"path": "n"}]]},
                       {"id": "three", "widget": "paragraph", "read": {"verb": "b"}, "lines": [[{"path": "n"}]]}]}"#,
    )
    .unwrap();
    let mut r = Replies::new();
    r.insert("one".into(), json!({"n": "first"}));
    r.insert("three".into(), json!({"n": "second"}));
    let area = Rect::new(0, 0, 12, 4);
    let mut buf = Buffer::empty(area);
    draw(&view, &r, &mut ViewState::default(), area, &mut buf);
    let text = rows(&buf);
    assert_eq!(text[0].trim_end(), "first");
    assert!(
        text[2].contains("second") && !text[2].starts_with("second"),
        "{text:?}"
    );
}
