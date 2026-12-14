//! THE OS BOUNDARY, enforced: no file of the crate's `src/` outside
//! `src/sys/linux/` may name the D-Bus crates or reach a process or the file
//! system. A scan of text, like the pure crate's `purity.rs`; tests are not
//! scanned.

use std::fs;
use std::path::{Path, PathBuf};

const FORBIDDEN: [&str; 5] = [
    "zbus",
    "zvariant",
    "std::process",
    "tokio::process",
    "std::fs",
];

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap_or_else(|e| panic!("cannot read {}: {e}", dir.display()))
    {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|x| x == "rs") {
            out.push(path);
        }
    }
}

/// The fewest sources the scan reads, and the fewest outside `src/sys/linux/` (the crate holds
/// more than this today): a wrong root reads nothing and proves nothing (#928).
const MIN_SOURCES: usize = 14;
const MIN_OUTSIDE: usize = 8;

/// The forbidden words found in `text`, as `<name>:<line>: `<word>`` lines.
fn violations(name: &str, text: &str) -> Vec<String> {
    let mut found = Vec::new();
    for (n, line) in text.lines().enumerate() {
        for word in FORBIDDEN.iter().filter(|w| line.contains(*w)) {
            found.push(format!("{name}:{}: `{word}`", n + 1));
        }
    }
    found
}

/// THE NEGATIVE CONTROL of the scan (#928): a planted violation of each kind is found by name.
#[test]
fn a_planted_violation_is_found() {
    for word in FORBIDDEN {
        let found = violations("planted.rs", &format!("fn ok() {{}}\nuse {word}::x;\n"));
        assert_eq!(found, vec![format!("planted.rs:2: `{word}`")]);
    }
    assert!(violations("clean.rs", "fn ok() {}\n").is_empty());
}

#[test]
fn the_os_is_reached_only_from_sys_linux() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let linux = src.join("sys").join("linux");
    let mut files = Vec::new();
    sources(&src, &mut files);
    assert!(
        files.iter().any(|f| f.starts_with(&linux)),
        "the scan must see src/sys/linux"
    );
    let outside: Vec<_> = files.iter().filter(|f| !f.starts_with(&linux)).collect();
    assert!(
        files.len() >= MIN_SOURCES && outside.len() >= MIN_OUTSIDE,
        "{} sources, {} outside src/sys/linux, fewer than {MIN_SOURCES} and {MIN_OUTSIDE}: a scan that reads nothing proves nothing",
        files.len(),
        outside.len()
    );
    let mut found = Vec::new();
    for file in outside {
        let text = fs::read_to_string(file).unwrap();
        found.extend(violations(&file.display().to_string(), &text));
    }
    assert!(
        found.is_empty(),
        "the OS is reached only from src/sys/linux:\n{}",
        found.join("\n")
    );
}
