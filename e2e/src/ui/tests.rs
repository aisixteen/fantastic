use super::*;
use regex::Regex;
use std::path::{Path, PathBuf};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().expect("e2e/ sits in the repo").to_path_buf()
}

/// A selector of the semantic attributes and nothing else: `[data-agent="…"]`, `[data-part="…"]`, `[data-part^="…"]`.
fn semantic(css: &str) -> bool {
    Regex::new(r#"^(\[data-(agent|part\^?)="([^"\\]|\\.)*"\])+$"#).expect("a valid pattern").is_match(css)
}

#[test]
fn a_query_is_the_two_attributes_alone() {
    assert_eq!(Q::agent("a").css(), r#"[data-agent="a"]"#);
    assert_eq!(Q::part("frame").css(), r#"[data-part="frame"]"#);
    assert_eq!(Q::of("a", "frame").css(), r#"[data-agent="a"][data-part="frame"]"#);
    assert_eq!(Q::keyed("view").css(), r#"[data-part^="view:"]"#);
    for q in [Q::agent("a"), Q::part("x"), Q::of("a b", "file:/p/q.txt"), Q::keyed("tile"), Q::of(r#"q"u\o"#, "n")] {
        assert!(semantic(&q.css()), "{}", q.css());
    }
}

#[test]
fn a_value_with_quotes_stays_inside_its_attribute() {
    assert_eq!(Q::agent(r#"a"]b"#).css(), r#"[data-agent="a\"]b"]"#);
    assert_eq!(Q::agent(r"a\b").css(), r#"[data-agent="a\\b"]"#);
    assert_eq!(Q::part("a\nb").css(), "[data-part=\"a\\a b\"]");
}

#[test]
fn every_path_the_driver_builds_is_semantic() {
    let pg_free = |path: &[Q]| js_path(path);
    let paths = [
        vec![Q::of("a", "frame")],
        vec![Q::of("a", "frame"), Q::part("frame-body")],
        vec![Q::part("action-popup"), Q::part("action-input")],
        vec![Q::part("action-popup"), Q::part("tile:terminal")],
        vec![Q::part("agents-list"), Q::of("b", "agent-row:chat"), Q::part("row-main")],
        vec![Q::part("agents-list"), Q::keyed("file")],
        vec![Q::part("kernels-list"), Q::keyed("kernel")],
        vec![Q::of("agents", "show-hide")],
    ];
    for p in paths {
        let arr: Vec<String> = serde_json::from_str(&pg_free(&p)).expect("a JSON array");
        assert_eq!(arr.len(), p.len());
        assert!(arr.iter().all(|s| semantic(s)), "{arr:?}");
    }
}

#[test]
fn a_read_answers_null_when_its_path_misses() {
    let b = read_body(&[Q::of("a", "frame")], "txt(e)");
    assert!(b.starts_with("opt(() => { const e = one([") && b.ends_with("return (txt(e)); })"), "{b}");
}

/// The strings of a `PARTS = [ … ]` declaration in `src`.
fn declared(src: &str) -> Vec<String> {
    let at = src.find("PARTS = [").unwrap_or_else(|| panic!("no PARTS declaration"));
    let end = at + src[at..].find(']').expect("the declaration closes");
    Regex::new(r#""([^"]+)""#).expect("a valid pattern").captures_iter(&src[at..end]).map(|c| c[1].to_string()).collect()
}

#[test]
fn the_parts_the_driver_addresses_are_declared_by_their_renderers() {
    for (file, parts) in PAGE_PARTS {
        let src = std::fs::read_to_string(repo().join(file)).unwrap_or_else(|e| panic!("{file}: {e}"));
        let have = declared(&src);
        for p in *parts {
            assert!(have.iter().any(|d| d == p), "{file} does not declare the part {p:?} (it declares {have:?})");
        }
    }
    let canvas = std::fs::read_to_string(repo().join(PAGE_PARTS[0].0)).expect("canvas.ts");
    let have = declared(&canvas);
    for c in FRAME_CONTROLS {
        assert!(have.iter().any(|d| d == c), "canvas.ts does not declare the control {c:?}");
    }
}

#[test]
fn the_frame_controls_the_driver_reads_pressed_are_set_pressed_by_the_page() {
    // Cell::pressed reads `aria-pressed` on pin, min and max; canvas.ts sets it from the plan's `pressedOf`
    let canvas = std::fs::read_to_string(repo().join(PAGE_PARTS[0].0)).expect("canvas.ts");
    assert!(canvas.contains("for (const [part, on] of pressedOf(v))") && canvas.contains(r#"setAttribute("aria-pressed", String(on))"#), "canvas.ts binds pressedOf to aria-pressed");
    let state = std::fs::read_to_string(repo().join("src/tui/web/canvas/src/bundles/canvas/canvas_state.ts")).expect("canvas_state.ts");
    let at = state.find("export const pressedOf").expect("canvas_state.ts declares pressedOf");
    let decl = &state[at..at + state[at..].find("];").expect("pressedOf closes")];
    for c in ["pin", "min", "max"] {
        assert!(FRAME_CONTROLS.contains(&c), "{c} is a frame control");
        assert!(decl.contains(&format!("[\"{c}\", v.")), "pressedOf says whether {c} is pressed: {decl}");
    }
}

#[test]
fn the_declarations_are_found_in_each_renderer() {
    assert_eq!(declared("x\nexport const PARTS = [\"a\", \"b:\"] as const;\n"), ["a", "b:"]);
    assert_eq!(declared("var PARTS = [\"kernels-list\", \"kernel:\"];"), ["kernels-list", "kernel:"]);
}

// ── the probes the driver serves ──────────────────────────────────────────────

/// What only markup-aware code writes: a DOM query, a class or attribute selector, a shadow
/// root, or a harness helper that carries its own selectors.
const MARKUP: &[&str] = &[
    "querySelector",
    "getElementById",
    "elementFromPoint",
    "closest(",
    "classList",
    "shadowRoot",
    ".agent-frame",
    ".frame-body",
    "[data-",
    "CHAT_ROOTS",
    "chat_eval",
    "chat_drawn",
    "in_cell",
    "deep_all",
    "cell_sel",
    "frame_eval",
    "XTERM_TEXT",
    "screen_head",
    "rig::spot",
    "open_tree",
    "reveal(",
    "click_button",
];

/// The canvas probes NOT on the driver yet (#921 moves them group by group): each still
/// writes markup of its own. A probe leaves this list when it moves; a moved probe that
/// writes markup again fails [`moved_probes_write_no_markup`].
const NOT_MOVED: &[&str] = &[
    "E157_chat_view_renders",
    "E158_sidebar_render",
    "E275_agent_page",
    "E276_canvas_layout",
    "E280_chat_hidden_thinking",
    "E281_chat_long_text_badge_gone",
    "E43_make_panel",
    "E44_bus_wire",
    "E47_pdf_panel",
    "E50_remember",
    "E53_panel_types",
    "E54_media",
    "E56_dev_reactive",
    "E58_prototype",
    "E59_calc",
    "E61_canvas_cells",
    "E62_mcp_server",
    "E63_prompt_file",
    "E65_load",
    "E66_render_fidelity",
    "E68_html_bundle",
    "E70_mobile_scroll",
    "E71_full_return",
    "E80_terminal_zoom_click",
    "E87_skins",
    "E88_terminal_renderer",
    "E89_file_tree",
    "E90_tree_drag",
];

/// Every canvas probe: its dir name and source.
fn canvas_probes() -> Vec<(String, String)> {
    let dir = repo().join("src/tui/e2e/tests/canvas");
    let mut v: Vec<(String, String)> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .flatten()
        .filter_map(|e| {
            let src = std::fs::read_to_string(e.path().join("probe.rs")).ok()?;
            Some((e.file_name().to_string_lossy().into_owned(), src))
        })
        .collect();
    v.sort();
    v
}

/// The markup a probe source writes (its test module included: a probe's tests pin what it writes).
fn markup_in(src: &str) -> Vec<&'static str> {
    MARKUP.iter().copied().filter(|m| src.contains(m)).collect()
}

#[test]
fn moved_probes_write_no_markup() {
    let probes = canvas_probes();
    assert!(probes.len() >= 50, "the canvas probes were not found ({})", probes.len());
    let mut bad = Vec::new();
    for (name, src) in &probes {
        let m = markup_in(src);
        if !NOT_MOVED.contains(&name.as_str()) && !m.is_empty() {
            bad.push(format!("{name}: {m:?}"));
        }
    }
    assert!(bad.is_empty(), "probes on the driver write markup of their own:\n  {}", bad.join("\n  "));
}

#[test]
fn the_list_of_probes_not_moved_is_current() {
    let probes = canvas_probes();
    for n in NOT_MOVED {
        let (_, src) = probes.iter().find(|(p, _)| p == n).unwrap_or_else(|| panic!("{n} is in NOT_MOVED but is no canvas probe"));
        assert!(!markup_in(src).is_empty(), "{n} writes no markup any more: take it off NOT_MOVED");
    }
}

#[test]
fn the_markup_scan_sees_a_selector() {
    assert_eq!(markup_in("pg.js(\"document.querySelector('.x')\")"), ["querySelector"]);
    assert_eq!(markup_in("let n = ui.canvas().cells().await?;"), Vec::<&str>::new());
    assert!(markup_in("const B: &str = \"[...document.querySelectorAll('.agent-frame .frame-body')]\";").len() >= 3);
}

#[test]
fn a_typed_line_must_show_beyond_what_the_buffer_held() {
    assert!(!line_is_new("$ echo hi\nhi\n", "$ echo hi\nhi\n", "echo hi"));
    assert!(line_is_new("$ echo hi\nhi\n", "$ echo hi\nhi\n$ echo hi\n", "echo hi"));
    assert!(line_is_new("$ \n", "$ echo hi\n", "echo hi"));
}
