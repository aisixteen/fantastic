//! The bundle's own: its renderer.

use crate::chat_bundle::AiChatBundle;
use fantastic_kernel::bundle::Handler;
use serde_json::Map;

/// The chat's renderer: an ES module the page mounts, keeping the DOM the twins read.
#[test]
fn renderer_is_declared() {
    let source = AiChatBundle.renderer(&Map::new()).expect("the chat has a renderer");
    assert!(source.contains("export function mount(ctx)"), "an ES module with mount");
    for kept in ["id=\"dialog\"", "\"msg\"", "\"who \"", "\"inq\"", "\"tools\"", "ctx.agent.call", "ctx.agent.reflect()", "ctx.agent.on", "ctx.page.mount"] {
        assert!(source.contains(kept), "the renderer keeps {kept}");
    }
    assert!(!source.contains("fantastic."), "no page global: only ctx");
    assert!(source.contains("// pure\n") && source.contains("// end pure"), "the pure block the logic tests read");
}

/// #983: an exec job's end message is drawn muted (not the person's bubble) with its JSON pretty-printed;
/// the behaviour is run in src/tui/web/canvas/tests/chat_renderer.test.ts, this keeps the renderer's parts.
#[test]
fn exec_end_message_is_muted_and_formatted() {
    let source = AiChatBundle.renderer(&Map::new()).expect("the chat has a renderer");
    for kept in ["[exec job ", "JSON.stringify(v, null, 2)", ".who.muted .msg", "muted: true", "(muted ? \" muted\" : \"\")", "it.muted === true"] {
        assert!(source.contains(kept), "the renderer keeps {kept}");
    }
}

/// The chat's ratatui view parses, draws the conversation it is given, and subscribes
/// with the front end's row inbox.
#[test]
fn chat_ratatui_view_draws_rows_and_subscribes() {
    let source = AiChatBundle.ratatui(&Map::new()).expect("the chat ships a ratatui view");
    let view = fantastic_ratatui::parse(&source).expect("the view parses");
    let sub = view.subscribe.as_ref().expect("the chat subscribes");
    assert_eq!(sub.verb, "watch");
    let filled = fantastic_ratatui::fill_watcher(&serde_json::Value::Object(sub.args.clone()), "me#rows");
    assert_eq!(filled["watcher"], "me#rows");
    let mut replies = fantastic_ratatui::Replies::new();
    replies.insert("rows".into(), serde_json::json!({"rows": [{"role": "user", "content": "hello there"}, {"role": "assistant", "content": "hi back"}]}));
    let text = fantastic_ratatui::render_lines(&view, &replies, 40, 12).join("\n");
    for want in ["Conversation", "user  hello there", "assistant  hi back", "Say"] {
        assert!(text.contains(want), "{want} missing in:\n{text}");
    }
}
