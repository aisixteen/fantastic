//! PLATFORM CODE STAYS IN `src/sys`: no other source of the shell names a
//! platform or a platform crate. The scan is of text, so a forbidden word in a
//! comment fails it too.

use std::fs;
use std::path::{Path, PathBuf};

const FORBIDDEN: [&str; 6] = [
    "cfg(target_os",
    "cfg(windows)",
    "cfg(unix)",
    "objc2",
    "windows_version",
    "window_vibrancy",
];

/// The fewest source files the scan reads (the shell holds 14 on 2026-12-11):
/// a wrong root or a symlink that reads none fails here (#928).
const MIN_FILES: usize = 10;

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display())) {
        let path = entry.expect("an entry").path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|x| x == "rs") {
            out.push(path);
        }
    }
}

/// The shell's `src` dir.
fn src() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src")
}

/// Every source file of the shell, `(path, text)`.
fn read_sources() -> Vec<(PathBuf, String)> {
    let mut files = Vec::new();
    sources(&src(), &mut files);
    files
        .into_iter()
        .map(|file| {
            let text = fs::read_to_string(&file).expect("a source");
            (file, text)
        })
        .collect()
}

/// Every forbidden word in a file of `files` outside `sys`, as `path:line: `word``.
fn platform_words(files: &[(PathBuf, String)], sys: &Path) -> Vec<String> {
    let mut found = Vec::new();
    for (file, text) in files.iter().filter(|(f, _)| !f.starts_with(sys)) {
        for (n, line) in text.lines().enumerate() {
            for word in FORBIDDEN.iter().filter(|w| line.contains(*w)) {
                found.push(format!("{}:{}: `{word}`", file.display(), n + 1));
            }
        }
    }
    found
}

#[test]
fn platform_code_stays_in_src_sys() {
    let files = read_sources();
    assert!(
        files.iter().any(|(f, _)| f.ends_with("main.rs")),
        "the scan sees the sources"
    );
    assert!(
        files.len() >= MIN_FILES,
        "the scan read {} source files, fewer than {MIN_FILES}: a scan that reads nothing proves nothing",
        files.len()
    );
    let found = platform_words(&files, &src().join("sys"));
    assert!(
        found.is_empty(),
        "platform code outside src/sys:\n{}",
        found.join("\n")
    );
}

/// THE NEGATIVE CONTROL of `platform_code_stays_in_src_sys` (#928): the shell's
/// own sources plus a planted file outside `src/sys` that names `cfg(windows)`
/// fail the scan, and the failure names the planted file, its line and the
/// word; the same line planted inside `src/sys` passes. The plants are in
/// memory, so nothing on disk needs restoring.
#[test]
fn a_planted_platform_word_fails_the_scan_by_name() {
    let (src, mut files) = (src(), read_sources());
    let sys = src.join("sys");
    assert!(
        platform_words(&files, &sys).is_empty(),
        "no platform word before the plant"
    );
    let line = "#[cfg(windows)]\nfn f() {}\n".to_string();
    files.push((sys.join("planted.rs"), line.clone()));
    assert!(
        platform_words(&files, &sys).is_empty(),
        "src/sys may name a platform"
    );
    let planted = src.join("planted.rs");
    files.push((planted.clone(), line));
    assert_eq!(
        platform_words(&files, &sys),
        vec![format!("{}:1: `cfg(windows)`", planted.display())]
    );
}
