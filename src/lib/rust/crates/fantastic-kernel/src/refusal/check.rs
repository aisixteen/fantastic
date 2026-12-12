//! Source checks for a crate's resource file of refusal texts (#760 item 4). The file
//! is a [`Texts`] (`crate::texts`); these checks keep the calls and the file in step,
//! and keep refusal prose out of the code.

use crate::texts::Texts;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// The `.rs` files under `root`.
fn rust_files(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut open = vec![root.to_path_buf()];
    while let Some(path) = open.pop() {
        if path.is_dir() {
            for entry in std::fs::read_dir(&path).expect("read_dir") {
                open.push(entry.expect("dir entry").path());
            }
        } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
            files.push(path);
        }
    }
    files.sort();
    files
}

/// The parameter names of a template, in order of appearance (`{{` and `}}` are
/// literal braces).
fn params_of(template: &str) -> Vec<&str> {
    let mut names = Vec::new();
    let mut rest = template;
    while let Some(i) = rest.find(['{', '}']) {
        let tail = &rest[i..];
        if tail.starts_with("{{") || tail.starts_with("}}") {
            rest = &tail[2..];
        } else if let Some(end) = tail.find('}').filter(|_| tail.starts_with('{')) {
            names.push(&tail[1..end]);
            rest = &tail[end + 1..];
        } else {
            rest = &tail[1..];
        }
    }
    names
}

/// Every call of a `text` function with a literal key in the `.rs` files under `root`
/// checked against `texts`: the key is held and the names are exactly its text's
/// parameters; then every key is used by some call. Each problem is one line,
/// `path: why`.
#[must_use]
pub fn check_sources(texts: &Texts, root: &Path) -> Vec<String> {
    let mut problems = Vec::new();
    let mut used = BTreeSet::new();
    for path in rust_files(root) {
        let src = std::fs::read_to_string(&path).expect("read source");
        for (key, names) in text_calls(&src) {
            used.insert(key.to_string());
            match texts.get(key) {
                None => problems.push(format!("{}: no text {key:?}", path.display())),
                Some(template) => {
                    let mut want = params_of(template);
                    let mut got = names;
                    want.sort_unstable();
                    want.dedup();
                    got.sort_unstable();
                    if want != got {
                        problems.push(format!(
                            "{}: {key:?} takes {want:?}, called with {got:?}",
                            path.display()
                        ));
                    }
                }
            }
        }
    }
    for key in texts.keys() {
        if !used.contains(key) {
            problems.push(format!("{}: text {key:?} is never used", root.display()));
        }
    }
    problems
}

/// The callees whose arguments are a refusal or an error.
const ERROR_CALLEES: [&str; 8] = [
    "refusal(",
    "refusal_hint(",
    "bad(",
    "missing(",
    "not_here(",
    "Err(",
    "map_err(",
    "ok_or_else(",
];

/// Every string literal of two words (letters, one space, letters) inside the
/// arguments of an [`ERROR_CALLEES`] call in the `.rs` files under `root` except the
/// test files (`tests*.rs`, a `tests` folder): prose of a refusal that stayed in code
/// instead of the resource file. Each problem is one line, `path: literal`.
#[must_use]
pub fn inline_prose(root: &Path) -> Vec<String> {
    let mut problems = Vec::new();
    for path in rust_files(root) {
        let is_test = path.components().any(|c| {
            let n = c.as_os_str().to_string_lossy();
            n == "tests" || (n.starts_with("tests") && n.ends_with(".rs"))
        });
        if is_test {
            continue;
        }
        let src: String = std::fs::read_to_string(&path)
            .expect("read source")
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        for callee in ERROR_CALLEES {
            let mut from = 0;
            while let Some(i) = src[from..].find(callee) {
                let at = from + i;
                from = at + callee.len();
                if src[..at]
                    .chars()
                    .next_back()
                    .is_some_and(|c| c.is_alphanumeric() || c == '_')
                {
                    continue;
                }
                for lit in literals(args(&src[from..])) {
                    if is_prose(&lit) {
                        problems.push(format!("{}: {lit:?}", path.display()));
                    }
                }
            }
        }
    }
    problems
}

/// The text of a call's arguments: `after` is the source just after the opening
/// parenthesis, and the arguments end at the matching closing one (string literals
/// skipped).
fn args(after: &str) -> &str {
    let mut depth = 1usize;
    let mut chars = after.char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '"' => {
                while let Some((_, q)) = chars.next() {
                    match q {
                        '\\' => {
                            chars.next();
                        }
                        '"' => break,
                        _ => {}
                    }
                }
            }
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => {
                depth -= 1;
                if depth == 0 {
                    return &after[..i];
                }
            }
            _ => {}
        }
    }
    after
}

/// The string literals of `src`, unescaped only as far as the check needs (an
/// escaped character is kept as it is written).
fn literals(src: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = src.chars();
    while let Some(c) = chars.next() {
        if c != '"' {
            continue;
        }
        let mut lit = String::new();
        while let Some(q) = chars.next() {
            match q {
                '\\' => {
                    lit.push(q);
                    if let Some(n) = chars.next() {
                        lit.push(n);
                    }
                }
                '"' => break,
                _ => lit.push(q),
            }
        }
        out.push(lit);
    }
    out
}

/// Two words of letters with one space between.
fn is_prose(lit: &str) -> bool {
    let b = lit.as_bytes();
    b.windows(3)
        .any(|w| w[0].is_ascii_alphabetic() && w[1] == b' ' && w[2].is_ascii_alphabetic())
}

/// The calls of a `text` function in `src`: each literal key with the literal names of
/// its parameter list. A call is `text` and an opening parenthesis after a character
/// that cannot end an identifier or a string, with a string literal first (after any
/// whitespace); a parameter is a parenthesis, then a string literal and a comma.
fn text_calls(src: &str) -> Vec<(&str, Vec<&str>)> {
    let mut calls = Vec::new();
    let mut from = 0;
    while let Some(i) = src[from..].find("text(") {
        let at = from + i;
        from = at + 5;
        if src[..at]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '"')
        {
            continue;
        }
        let Some(rest) = src[at + 5..].trim_start().strip_prefix('"') else {
            continue;
        };
        let Some(end) = rest.find('"') else { break };
        let key = &rest[..end];
        let after = rest[end + 1..].trim_start();
        let mut names = Vec::new();
        if let Some(list) = after.strip_prefix(',').map(str::trim_start).and_then(|a| a.strip_prefix("&[")) {
            let mut depth = 1usize;
            let mut close = list.len();
            for (j, c) in list.char_indices() {
                match c {
                    '[' | '(' => depth += 1,
                    ']' | ')' => {
                        depth -= 1;
                        if depth == 0 {
                            close = j;
                            break;
                        }
                    }
                    _ => {}
                }
            }
            let list = &list[..close];
            let mut k = 0;
            while let Some(p) = list[k..].find('(') {
                k += p + 1;
                let Some(open) = list[k..].trim_start().strip_prefix('"') else {
                    continue;
                };
                let start = list.len() - open.len();
                let Some(q) = list[start..].find('"') else { break };
                if list[start + q + 1..].trim_start().starts_with(',') {
                    names.push(&list[start..start + q]);
                }
                k = start + q + 1;
            }
        }
        calls.push((key, names));
    }
    calls
}


#[cfg(test)]
#[path = "check_tests.rs"]
mod tests;
