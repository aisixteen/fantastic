//! A HOST bundle describes CAPABILITY only. A static scan, no kernel.
//!
//! The decoupling rule: the `sentence` an LLM reads off a host bundle's `reflect` must not name
//! any frontend or client tech. The host is client-agnostic: it says
//! what it DOES and its verb and event surface; the FRONTEND bundle declares which host
//! capability it fronts, and the pairing is woven from those two self-descriptions.
//!
//! The scan runs over `crates/bundles`: every source line that sets a `sentence` literal, in the
//! bundle sources (test files and examples are not the bundle contract), holds no token of `DENY`
//! (case-insensitive). The `web` bundle genuinely serves vendored
//! assets, so the asset file names are tolerated there; its prose must still avoid client framing.
//!
//! This crate owns the check because it is the one every bundle depends on for its shared text
//! conventions, and the scan reads all of them from one place.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// Client-intent tokens a HOST sentence must not contain.
const DENY: [&str; 21] = [
    "xterm",
    "iframe",
    "ai_chat_webapp",
    "chat_ui",
    "settings_ui",
    "html_agent",
    "gl_agent",
    "telemetry_pane",
    "terminal_webapp",
    "canvas_webapp",
    "the ui",
    "chat ui",
    "ui state",
    "ui,",
    "browser frame",
    "browser-pastable",
    "browser-bus",
    "broadcastchannel",
    "transport.js",
    "browser",
    "javascript",
];
/// Asset names the `web` bundle serves.
const WEB_ASSET_TOKENS: [&str; 2] = ["transport.js", "xterm"];
/// A source path that is a test or an example, not the bundle contract.
const TEST_MARKERS: [&str; 3] = ["/tests/", "/examples/", "/test_"];

fn leaks(text: &str, web: bool) -> Vec<&'static str> {
    let low = text.to_lowercase();
    DENY.iter()
        .copied()
        .filter(|w| low.contains(w) && !(web && WEB_ASSET_TOKENS.contains(w)))
        .collect()
}

fn is_web(path: &str) -> bool {
    path.contains("/web/") || path.contains("fantastic-web/")
}

/// A bundle source that is a test file (`tests.rs`, `tests_*.rs`) or under a tests/examples dir.
fn is_test_source(path: &str) -> bool {
    let file = path.rsplit('/').next().unwrap_or("");
    file.starts_with("tests") || TEST_MARKERS.iter().any(|m| path.contains(m))
}

/// Every file and dir under `dir`, recursively.
fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                todo.push(p.clone());
            }
            out.push(p);
        }
    }
    out
}

fn read_lossy(path: &Path) -> String {
    std::fs::read(path)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default()
}

/// The fewest non-test bundle sources the scan reads (91 on 2026-12-11) and the fewest `sentence`
/// lines it checks (29): a wrong root or a symlink that reads none fails here (#928).
const MIN_SOURCES: usize = 80;
const MIN_SENTENCES: usize = 25;

/// One bundle source the scan checks (not a test).
struct File {
    /// The path relative to the scan's base.
    rel: String,
    text: String,
}

/// Every non-test `.rs` under `root` (`target/` left out), paths relative to `base`.
fn read_tree(root: &Path, base: &Path) -> Vec<File> {
    let mut out = Vec::new();
    for f in walk(root) {
        let rel = f
            .strip_prefix(base)
            .unwrap_or(&f)
            .to_string_lossy()
            .replace('\\', "/");
        if rel.contains("/target/") {
            continue;
        }
        let name = f.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if name.ends_with(".rs") && !is_test_source(&rel) {
            out.push(File {
                text: read_lossy(&f),
                rel,
            });
        }
    }
    out
}

/// `(sentence leaks, sentence lines scanned)` over `files`, each leak as
/// `path:line :: sentence :: token`.
fn scan(files: &[File]) -> (BTreeSet<String>, usize) {
    let mut sentences = BTreeSet::new();
    let mut n_sentences = 0;
    for File { rel, text } in files {
        for (i, line) in text.lines().enumerate() {
            if line.to_lowercase().contains("sentence")
                && (line.contains('"') || line.contains('\''))
            {
                n_sentences += 1;
                for w in leaks(line, is_web(rel)) {
                    sentences.insert(format!("{rel}:{} :: sentence :: {w:?}", i + 1));
                }
            }
        }
    }
    (sentences, n_sentences)
}

/// The scan's files: everything under `crates/bundles`, paths relative to `crates`.
fn bundle_files() -> (PathBuf, Vec<File>) {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("the crates dir");
    let root = crates.join("bundles");
    let files = read_tree(&root, crates);
    (root, files)
}

#[test]
fn reflect_sentences_name_no_client_tech() {
    let (root, files) = bundle_files();
    let (sentences, n_sentences) = scan(&files);
    println!(
        "scanned {} sources and {n_sentences} sentence lines under {}",
        files.len(),
        root.display()
    );
    assert!(files.len() >= MIN_SOURCES, "the scan read {} bundle sources, fewer than {MIN_SOURCES} (a scan that reads nothing proves nothing)", files.len());
    assert!(n_sentences >= MIN_SENTENCES, "the scan found {n_sentences} `sentence` lines, fewer than {MIN_SENTENCES} (a scan that reads nothing proves nothing)");
    assert!(
        sentences.is_empty(),
        "reflect sentences are client-agnostic: {sentences:?}"
    );
}

/// THE NEGATIVE CONTROL of `reflect_sentences_name_no_client_tech` (#928): the real bundle files
/// plus a planted source line that names client tech fail the scan, and the leak names its
/// planted file, its line and its token. The plant is in memory, so nothing on disk needs
/// restoring.
#[test]
fn planted_client_words_fail_the_scan_by_name() {
    let (_, mut files) = bundle_files();
    let (sentences, _) = scan(&files);
    assert!(sentences.is_empty(), "no leak before the plant");
    files.push(File {
        rel: "bundles/fantastic-planted/src/lib.rs".into(),
        text: "//! planted\nconst SENTENCE: &str = \"an iframe of the store\";\n".into(),
    });
    let (sentences, _) = scan(&files);
    assert_eq!(
        sentences.into_iter().collect::<Vec<_>>(),
        vec!["bundles/fantastic-planted/src/lib.rs:2 :: sentence :: \"iframe\"".to_string()]
    );
}

#[test]
fn a_client_word_is_a_leak_and_a_web_asset_name_is_not() {
    assert_eq!(leaks("renders in a browser", false), vec!["browser"]);
    assert!(leaks("serves xterm.min.js", true).is_empty());
    assert_eq!(leaks("serves xterm.min.js", false), vec!["xterm"]);
    assert!(leaks("a store of records", false).is_empty());
}

#[test]
fn test_sources_are_not_the_contract() {
    assert!(is_test_source(
        "src/lib/rust/crates/bundles/fantastic-web/src/tests_two_way.rs"
    ));
    assert!(is_test_source("src/lib/rust/crates/bundles/x/src/tests.rs"));
    assert!(!is_test_source(
        "src/lib/rust/crates/bundles/fantastic-web/src/lib.rs"
    ));
}
