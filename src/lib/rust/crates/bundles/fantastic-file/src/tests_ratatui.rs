//! The ratatui views of the bundle's records: a file view, a folder view and the bridge.

use fantastic_kernel::bundle::Handler;
use fantastic_ratatui::{fill_row, parse, render_lines, RatatuiView, Replies};
use serde_json::{json, Value};

fn view_of(meta: Value) -> RatatuiView {
    let Value::Object(meta) = meta else {
        panic!("a record")
    };
    let source = crate::FileBundle::default()
        .ratatui(&meta)
        .expect("every record of the bundle ships a view");
    parse(&source).expect("the view parses")
}

fn listing() -> Value {
    json!({"path": "", "files": [
        {"name": "docs", "path": "docs", "type": "dir"},
        {"name": "main.rs", "path": "main.rs", "type": "file", "size": 120}]})
}

/// A folder view lists its directory, Enter lists the selected entry's path into the same
/// table, its change events read the table again, and it subscribes to its own relay (`watch`).
#[test]
fn a_folder_view_lists_and_enters_a_directory() {
    let view = view_of(json!({"view": "folder", "path": "src"}));
    let mut replies = Replies::new();
    replies.insert("entries".into(), listing());
    let text = render_lines(&view, &replies, 60, 8).join("\n");
    for want in ["docs", "dir", "main.rs", "file", "120"] {
        assert!(text.contains(want), "{want} missing in:\n{text}");
    }
    let b = view.block("entries").expect("entries");
    let enter = b.enter.as_ref().expect("enter");
    assert_eq!(
        (enter.verb.as_str(), enter.into.as_deref()),
        ("list", Some("entries"))
    );
    let args = fill_row(&Value::Object(enter.args.clone()), &json!({"path": "docs"}));
    assert_eq!(args, json!({"path": "docs"}));
    for ev in ["added", "changed", "removed"] {
        assert_eq!(view.on.get(ev), Some(&vec!["entries".to_string()]), "{ev}");
    }
    assert_eq!(
        view.subscribe.as_ref().map(|c| c.payload(None)),
        Some(json!({"type": "watch"}))
    );
}

/// The bridge lists its root and holds no relay: it has no `watch` verb.
#[test]
fn the_bridge_lists_and_subscribes_to_nothing() {
    let view = view_of(json!({"root": "/srv"}));
    assert!(view.subscribe.is_none() && view.on.is_empty());
    let mut replies = Replies::new();
    replies.insert("entries".into(), listing());
    let text = render_lines(&view, &replies, 60, 8).join("\n");
    assert!(text.contains("docs") && text.contains("main.rs"), "{text}");
}

/// A file view shows the path, the line count and the page's lines, never offers a write, and
/// subscribes to its own relay (`watch`).
#[test]
fn a_file_view_shows_its_text_read_only() {
    let view = view_of(json!({"view": "file", "path": "notes.txt"}));
    let page = json!({"path": "notes.txt", "total": 2, "version": "abc123", "eof": true,
        "lines": [{"n": 1, "text": "first line"}, {"n": 2, "text": "second line"}]});
    let mut replies = Replies::new();
    replies.insert("head".into(), page.clone());
    replies.insert("text".into(), page);
    let text = render_lines(&view, &replies, 70, 10).join("\n");
    for want in [
        "notes.txt",
        "lines 2",
        "abc123",
        "first line",
        "second line",
    ] {
        assert!(text.contains(want), "{want} missing in:\n{text}");
    }
    for b in &view.blocks {
        assert!(
            b.input.is_none() && b.enter.is_none(),
            "{}: no edit, no save",
            b.id
        );
        assert!(
            b.read.as_ref().is_some_and(|r| r.verb == "read"),
            "{}",
            b.id
        );
    }
    assert_eq!(view.on.get("changed").map(Vec::len), Some(2));
    assert_eq!(
        view.subscribe.as_ref().map(|c| c.payload(None)),
        Some(json!({"type": "watch"}))
    );
}
