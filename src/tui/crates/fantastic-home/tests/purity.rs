//! PURITY, enforced: no source file of the crate may reach the OS, the clock,
//! the environment or a runtime, nor step outside safe Rust. The scan is of
//! text, so a forbidden word in a comment fails it too.

use std::fs;
use std::path::{Path, PathBuf};

/// What no source file may contain.
const FORBIDDEN: [&str; 7] = [
    "std::fs",
    "std::process",
    "std::net",
    "std::time",
    "std::env",
    "tokio",
    "unsafe",
];

/// The fewest source files the scan reads (the crate holds 7 on 2026-12-11):
/// a wrong root or a symlink that reads none fails here (#928).
const MIN_FILES: usize = 5;

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries =
        fs::read_dir(dir).unwrap_or_else(|e| panic!("cannot read {}: {e}", dir.display()));
    for entry in entries {
        let path = entry
            .unwrap_or_else(|e| panic!("cannot read an entry of {}: {e}", dir.display()))
            .path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|x| x == "rs") {
            out.push(path);
        }
    }
}

/// Every source file of the crate, `(path, text)`.
fn read_sources() -> Vec<(String, String)> {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    sources(&src, &mut files);
    files
        .iter()
        .map(|file| {
            let text = fs::read_to_string(file)
                .unwrap_or_else(|e| panic!("cannot read {}: {e}", file.display()));
            (file.display().to_string(), text)
        })
        .collect()
}

/// Every forbidden word in `files`, as `path:line: `word``.
fn impurities(files: &[(String, String)]) -> Vec<String> {
    let mut found = Vec::new();
    for (file, text) in files {
        for (n, line) in text.lines().enumerate() {
            for word in FORBIDDEN.iter().filter(|w| line.contains(*w)) {
                found.push(format!("{file}:{}: `{word}`", n + 1));
            }
        }
    }
    found
}

#[test]
fn the_sources_are_pure() {
    let files = read_sources();
    assert!(
        files.len() >= MIN_FILES,
        "the scan read {} source files, fewer than {MIN_FILES}: a scan that reads nothing proves nothing",
        files.len()
    );
    let found = impurities(&files);
    assert!(
        found.is_empty(),
        "the crate must stay pure:\n{}",
        found.join("\n")
    );
}

/// THE NEGATIVE CONTROL of `the_sources_are_pure` (#928): the crate's own
/// sources plus one planted file that names `std::fs` fail the scan, and the
/// failure names the planted file, its line and the word. The plant is in
/// memory, so nothing on disk needs restoring.
#[test]
fn a_planted_impurity_fails_the_scan_by_name() {
    let mut files = read_sources();
    assert!(
        impurities(&files).is_empty(),
        "the sources are pure before the plant"
    );
    files.push((
        "src/planted.rs".to_string(),
        "//! planted\nuse std::fs;\n".to_string(),
    ));
    assert_eq!(
        impurities(&files),
        vec!["src/planted.rs:2: `std::fs`".to_string()]
    );
}
