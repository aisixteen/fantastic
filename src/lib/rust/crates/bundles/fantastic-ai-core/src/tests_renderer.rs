//! The bundle's own: its renderer.

use crate::chat_bundle::AiChatBundle;
use fantastic_kernel::bundle::Handler;
use serde_json::Map;

/// The chat's renderer: an ES module the page mounts, keeping the DOM the twins read.
#[test]
fn renderer_is_declared() {
    let source = AiChatBundle
        .renderer(&Map::new())
        .expect("the chat has a renderer");
    assert!(
        source.contains("export function mount(ctx)"),
        "an ES module with mount"
    );
    for kept in [
        "id=\"dialog\"",
        "\"msg\"",
        "\"who \"",
        "\"inq\"",
        "\"tools\"",
    ] {
        assert!(source.contains(kept), "the renderer keeps {kept}");
    }
    assert!(!source.contains("fantastic."), "no page global: only ctx");
}

/// #983: an exec job's end message is drawn muted (not the person's bubble) with its JSON pretty-printed;
/// the behaviour is run in src/tui/web/canvas/tests/chat_renderer.test.js, this keeps the renderer's parts.
#[test]
fn exec_end_message_is_muted_and_formatted() {
    let source = AiChatBundle
        .renderer(&Map::new())
        .expect("the chat has a renderer");
    for kept in ["[exec job ", ".who.muted .msg"] {
        assert!(source.contains(kept), "the renderer keeps {kept}");
    }
}

/// #1251: the chat view's state is its own module, served in front of the renderer; the view takes its
/// model from the page, registers for the page's reconnect, and draws the status row and the down control
/// from it. The behaviour is run in src/tui/web/canvas/tests/chat_state.test.js, chat_renderer.test.js
/// (the view-model) and chat_view_live.test.js; this keeps the order and the parts.
#[test]
fn chat_state_module_is_served_with_the_renderer() {
    let source = AiChatBundle
        .renderer(&Map::new())
        .expect("the chat has a renderer");
    let state = source
        .find("function cmNew(")
        .expect("the state module is in the served text");
    let mount = source
        .find("export function mount(ctx)")
        .expect("the renderer's mount");
    assert!(state < mount, "the state comes before the renderer");
    for kept in ["data-part=\"down\"", "\"live-status\""] {
        assert!(source.contains(kept), "the renderer keeps {kept}");
    }
}

/// The chat's ratatui view parses, draws the conversation it is given, shows the pass it
/// is in, sends the composer's text with `send`, and subscribes with the front end's row inbox.
#[test]
fn chat_ratatui_view_draws_rows_and_subscribes() {
    let source = AiChatBundle
        .ratatui(&Map::new())
        .expect("the chat ships a ratatui view");
    let view = fantastic_ratatui::parse(&source).expect("the view parses");
    let sub = view.subscribe.as_ref().expect("the chat subscribes");
    assert_eq!(sub.verb, "watch");
    let filled =
        fantastic_ratatui::fill_watcher(&serde_json::Value::Object(sub.args.clone()), "me#rows");
    assert_eq!(filled["watcher"], "me#rows");
    let mut replies = fantastic_ratatui::Replies::new();
    replies.insert("rows".into(), serde_json::json!({"rows": [{"role": "user", "content": "hello there"}, {"role": "assistant", "content": "hi back"}]}));
    replies.insert(
        "live".into(),
        serde_json::json!({"generating": true, "current": {"phase": "streaming"}}),
    );
    let text = fantastic_ratatui::render_lines(&view, &replies, 40, 14).join("\n");
    for want in [
        "Conversation",
        "user  hello there",
        "assistant  hi back",
        "Pass",
        "generating true  phase streaming",
        "Say",
    ] {
        assert!(text.contains(want), "{want} missing in:\n{text}");
    }
}

/// A row's text on several lines is drawn on as many lines of the list, and the composer sends
/// the typed text as `send {text, client_id}`.
#[test]
fn chat_ratatui_view_draws_every_line_of_a_row_and_sends_the_composer_text() {
    let source = AiChatBundle
        .ratatui(&Map::new())
        .expect("the chat ships a ratatui view");
    let view = fantastic_ratatui::parse(&source).expect("the view parses");
    let mut replies = fantastic_ratatui::Replies::new();
    replies.insert(
        "rows".into(),
        serde_json::json!({"rows": [{"role": "assistant", "content": "one\ntwo"}]}),
    );
    let lines = fantastic_ratatui::render_lines(&view, &replies, 40, 13);
    assert!(
        lines[1].contains("assistant  one") && lines[2].contains("two"),
        "{lines:?}"
    );
    let input = view
        .block("say")
        .and_then(|b| b.input.as_ref())
        .expect("the composer");
    assert_eq!(
        (
            input.verb.as_str(),
            input.arg.as_str(),
            input.into.as_deref()
        ),
        ("send", "text", None)
    );
    // the composer names its client: the front end fills `$client` with its own id
    let args =
        fantastic_ratatui::fill_client(&serde_json::Value::Object(input.args.clone()), "me_tab");
    assert_eq!(args, serde_json::json!({"client_id": "me_tab"}));
}

/// #1312: a row says who sent it, by the id it is stored with (`attributes.source`, the id the
/// web chat's header shows): another agent's its own, a person's the way it came in, the chat's
/// own answer the chat's. The id is the stored one, never read from the text.
#[test]
fn chat_ratatui_view_shows_the_stored_sender_of_each_row() {
    let source = AiChatBundle
        .ratatui(&Map::new())
        .expect("the chat ships a ratatui view");
    let view = fantastic_ratatui::parse(&source).expect("the view parses");
    let row = |role: &str, from: &str, content: &str| serde_json::json!({"role": role, "content": content, "attributes": {"source": from, "ts": 5.0}});
    let mut replies = fantastic_ratatui::Replies::new();
    replies.insert(
        "rows".into(),
        serde_json::json!({"rows": [
            row("user", "planner", "[from planner · msg 4] the plan is ready"),
            row("user", "cli", "[from planner] typed by a person"),
            row("assistant", "coder", "on it"),
        ]}),
    );
    let lines = fantastic_ratatui::render_lines(&view, &replies, 72, 16);
    for (line, want) in [
        "planner  user  [from planner · msg 4] the plan is ready",
        "cli  user  [from planner] typed by a person",
        "coder  assistant  on it",
    ]
    .iter()
    .enumerate()
    {
        // the block's border, then the row
        let drawn = lines[line + 1].trim_start_matches(|c: char| !c.is_ascii());
        assert!(
            drawn.starts_with(want),
            "{want} is not line {line} of:\n{}",
            lines.join("\n")
        );
    }
}

/// #1312: the app's own notes stay as they are. Each is stored with a `kind` (a notice, a
/// recall, a fold) under the chat's own id, and its row starts with its role: no id is shown.
#[test]
fn chat_ratatui_view_shows_no_sender_on_the_apps_own_notes() {
    let source = AiChatBundle
        .ratatui(&Map::new())
        .expect("the chat ships a ratatui view");
    let view = fantastic_ratatui::parse(&source).expect("the view parses");
    let note = |kind: &str| serde_json::json!({"role": "user", "kind": kind, "content": format!("a {kind}"), "attributes": {"source": "coder", "ts": 5.0}});
    let kinds = ["notice", "recall", "fold", "late"];
    let mut replies = fantastic_ratatui::Replies::new();
    replies.insert("rows".into(), serde_json::json!({"rows": kinds.map(note)}));
    let lines = fantastic_ratatui::render_lines(&view, &replies, 72, 16);
    for (line, kind) in kinds.iter().enumerate() {
        let drawn = lines[line + 1].trim_start_matches(|c: char| !c.is_ascii());
        assert!(
            drawn.starts_with(&format!("user  a {kind}")),
            "a {kind} is not line {line} of:\n{}",
            lines.join("\n")
        );
    }
}

/// A row, the end of a part or of a pass read the conversation again; a part's delta
/// reads nothing; a status and a part's start read the pass (and empty its streamed text).
#[test]
fn chat_ratatui_view_reads_on_the_events_that_move_the_conversation() {
    let source = AiChatBundle
        .ratatui(&Map::new())
        .expect("the chat ships a ratatui view");
    let view = fantastic_ratatui::parse(&source).expect("the view parses");
    let ids = |ev: &str| view.on.get(ev).cloned().unwrap_or_default();
    assert_eq!(ids("row"), ["rows"]);
    assert_eq!(ids("done"), ["rows", "live", "model"]);
    assert_eq!(ids("part_end"), ["rows", "live"]);
    assert_eq!(ids("status"), ["live"]);
    assert_eq!(ids("part_start"), ["live"]);
    assert!(
        !view.on.contains_key("part_delta") && !view.on.contains_key("*"),
        "a token never reads"
    );
}

/// One line under the pass says what the chat runs on, how full its context is and what it used.
#[test]
fn chat_ratatui_view_says_the_backend_the_model_and_the_use() {
    let source = AiChatBundle
        .ratatui(&Map::new())
        .expect("the chat ships a ratatui view");
    let view = fantastic_ratatui::parse(&source).expect("the view parses");
    let mut replies = fantastic_ratatui::Replies::new();
    replies.insert(
        "model".into(),
        serde_json::json!({"backend": "openai_backend", "model": "big-1", "context_window": 32768, "cache": {
            "last_pass": {"prompt_tokens": 1000}, "hit_ratio": 0.9,
            "totals": {"prompt": 100, "completion": 24, "cache_read": 900, "cache_write": 0}}}),
    );
    let text = fantastic_ratatui::render_lines(&view, &replies, 80, 18).join("\n");
    let want = "openai_backend  big-1  context 1000/32768  in 100+900 cached  out 24  hit 0.9";
    assert!(text.contains(want), "{want} missing in:\n{text}");
}

/// #1026: the pass block appends each `part_delta`'s text after the status line, so a pass's
/// text shows while it streams; status is read as before.
#[test]
fn chat_ratatui_view_appends_the_streamed_part_text_to_the_pass() {
    let source = AiChatBundle
        .ratatui(&Map::new())
        .expect("the chat ships a ratatui view");
    let view = fantastic_ratatui::parse(&source).expect("the view parses");
    let live = view.block("live").expect("the pass block");
    let append = live.append.as_ref().expect("the pass appends");
    assert_eq!(
        (append.event.as_str(), append.path.as_str()),
        ("part_delta", "text")
    );
    assert_eq!(
        live.read
            .as_ref()
            .map(|r| (r.verb.as_str(), r.args.is_empty())),
        Some(("status", true)),
        "status unchanged"
    );
    let mut replies = fantastic_ratatui::Replies::new();
    replies.insert("rows".into(), serde_json::json!({"rows": []}));
    replies.insert(
        "live".into(),
        serde_json::json!({"generating": true, "current": {"phase": "streaming"}}),
    );
    let mut state = fantastic_ratatui::ViewState::default();
    state.append("live", "The answer so ");
    state.append("live", "far");
    let text = fantastic_ratatui::render_lines_in(&view, &replies, &mut state, 40, 14).join("\n");
    for want in ["generating true  phase streaming", "The answer so far"] {
        assert!(text.contains(want), "{want} missing in:\n{text}");
    }
}
