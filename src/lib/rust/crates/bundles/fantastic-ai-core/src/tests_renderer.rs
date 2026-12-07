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
