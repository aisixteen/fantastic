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
/// test files ([`is_test_file`]): prose of a refusal that stayed in code
/// instead of the resource file. Each problem is one line, `path: literal`.
#[must_use]
pub fn inline_prose(root: &Path) -> Vec<String> {
    let mut problems = Vec::new();
    for path in rust_files(root) {
        if is_test_file(&path) {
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
        if let Some(list) = after
            .strip_prefix(',')
            .map(str::trim_start)
            .and_then(|a| a.strip_prefix("&["))
        {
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
                let Some(q) = list[start..].find('"') else {
                    break;
                };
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

/// A test file: under a `tests` folder, or named `tests*.rs` or `*_tests.rs`.
fn is_test_file(path: &Path) -> bool {
    path.components().any(|c| {
        let n = c.as_os_str().to_string_lossy();
        n == "tests" || (n.ends_with(".rs") && (n.starts_with("tests") || n.ends_with("_tests.rs")))
    })
}

/// The callees whose arguments no model reads: the terminal, a panic, an assertion.
const UNSEEN_CALLEES: [&str; 15] = [
    "eprintln!(",
    "elog!(",
    "println!(",
    "eprint!(",
    "print!(",
    "panic!(",
    "unreachable!(",
    "todo!(",
    "unimplemented!(",
    "assert!(",
    "assert_eq!(",
    "assert_ne!(",
    "debug_assert!(",
    "debug_assert_eq!(",
    ".expect(",
];

/// THE GENERIC CHECK (#760): every string literal of prose (two words, as
/// [`inline_prose`] reads them) in the `.rs` files under `root` that a model may read.
/// Left out: the test files ([`is_test_file`]) and the files `skip` names (paths
/// relative to `root`, `/` between parts), comment lines, attributes, the items under
/// `#[cfg(test)]`, and the arguments of an [`UNSEEN_CALLEES`] call. What is left is
/// prose the code builds for a reply: it belongs in the crate's resource file. Each
/// finding is one line, `<path relative to root>: <literal>`, in file order.
#[must_use]
pub fn prose_literals(root: &Path, skip: &[&str]) -> Vec<String> {
    let mut found = Vec::new();
    for path in rust_files(root) {
        let rel = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/");
        if is_test_file(&path) || skip.contains(&rel.as_str()) {
            continue;
        }
        let src: String = std::fs::read_to_string(&path)
            .expect("read source")
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        for lit in literals_outside(&src, &unseen_spans(&src)) {
            if is_prose(&lit) {
                found.push(format!("{rel}: {}", lit.replace('\n', "\\n")));
            }
        }
    }
    found
}

/// THE GENERIC CHECK as a crate runs it (#760): the prose a model may read that the
/// `.rs` files under `root` still build from a literal ([`prose_literals`], `skip` as
/// there) held against `debt`, the crate's list of what is left, one `<path relative to
/// root>: <literal>` a line (`#` lines are notes; a literal in `n` places is `n` lines).
/// Each problem is one line: a literal not on the list (put its text in the crate's
/// resource file), or a listed one that has left the code (drop its line from `debt_file`,
/// the list's name, said in the message).
#[must_use]
pub fn prose_debt_problems(root: &Path, skip: &[&str], debt: &str, debt_file: &str) -> Vec<String> {
    let mut count = std::collections::BTreeMap::<String, i64>::new();
    for f in prose_literals(root, skip) {
        *count.entry(f).or_default() += 1;
    }
    for l in debt
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
    {
        *count.entry(l.to_string()).or_default() -= 1;
    }
    let mut problems = Vec::new();
    for (f, n) in count {
        if n > 0 {
            problems.push(format!(
                "prose built in code, put it in the crate's resource file: {f}"
            ));
        } else if n < 0 {
            problems.push(format!(
                "no longer in the code, drop it from {debt_file}: {f}"
            ));
        }
    }
    problems
}

/// The byte spans of `src` no model reads: each attribute (`#[..]`, `#![..]`; the
/// item after a `#[cfg(test)]` with it) and the arguments of each
/// [`UNSEEN_CALLEES`] call.
fn unseen_spans(src: &str) -> Vec<(usize, usize)> {
    let lex = Lexed::of(src);
    let mut spans = Vec::new();
    let mut from = 0;
    while let Some(i) = src[from..].find('#') {
        let at = from + i;
        from = at + 1;
        if lex.in_literal(at) {
            continue;
        }
        let open = if src[at..].starts_with("#![") {
            at + 3
        } else if src[at..].starts_with("#[") {
            at + 2
        } else {
            continue;
        };
        let Some(close) = lex.closing(open) else {
            continue;
        };
        let mut end = close + 1;
        if src[at..end].replace(char::is_whitespace, "") == "#[cfg(test)]" {
            // the item: to its `;`, or through its braces
            let rest = &src[end..];
            let semi = rest.find(';').filter(|j| !lex.in_literal(end + j));
            let brace = rest.find('{').filter(|j| !lex.in_literal(end + j));
            end = match (semi, brace) {
                (Some(s), b) if b.is_none_or(|b| s < b) => end + s + 1,
                (_, Some(b)) => lex.closing(end + b + 1).map_or(src.len(), |c| c + 1),
                _ => src.len(),
            };
        }
        spans.push((at, end));
    }
    for callee in UNSEEN_CALLEES {
        let mut from = 0;
        while let Some(i) = src[from..].find(callee) {
            let at = from + i;
            from = at + callee.len();
            let bare = !callee.starts_with('.')
                && src[..at]
                    .chars()
                    .next_back()
                    .is_some_and(|c| c.is_alphanumeric() || c == '_');
            if bare || lex.in_literal(at) {
                continue;
            }
            let end = lex.closing(from).map_or(src.len(), |c| c + 1);
            spans.push((at, end));
        }
    }
    spans
}

/// The string literals of `src` (plain, byte and raw) that start outside every span
/// of `spans`, unescaped as [`literals`] reads them.
fn literals_outside(src: &str, spans: &[(usize, usize)]) -> Vec<String> {
    Lexed::of(src)
        .strings
        .into_iter()
        .filter(|(start, _)| !spans.iter().any(|(a, b)| a <= start && start < b))
        .map(|(start, end)| {
            let body = &src[start..end];
            let open = body.find('"').unwrap_or(0);
            if body[..open].contains('r') {
                // raw: the text between the quotes as it stands, `#`s off the end
                let hashes = open - body[..open].trim_end_matches('#').len();
                let close = body.len().saturating_sub(1 + hashes).max(open + 1);
                return body[open + 1..close].to_string();
            }
            continued(
                &literals(&body[open..])
                    .into_iter()
                    .next()
                    .unwrap_or_default(),
            )
        })
        .collect()
}

/// `lit` on one line: a `\` that ends a line joins it to the next one's text (the
/// leading whitespace dropped, as Rust reads it), and any other line break reads `\n`.
fn continued(lit: &str) -> String {
    let mut out = String::new();
    let mut lines = lit.split('\n');
    if let Some(first) = lines.next() {
        out.push_str(first);
    }
    for line in lines {
        match out.strip_suffix('\\') {
            Some(joined) => {
                out.truncate(joined.len());
                out.push_str(line.trim_start());
            }
            None => {
                out.push_str("\\n");
                out.push_str(line);
            }
        }
    }
    out
}

/// Where the literals of a source are: each string literal (from its first byte, a
/// `b` or `r` prefix included, to past its closing quote) and each char literal.
struct Lexed<'a> {
    src: &'a str,
    strings: Vec<(usize, usize)>,
    chars: Vec<(usize, usize)>,
    /// Each literal's start to its end.
    ends: std::collections::HashMap<usize, usize>,
}

impl<'a> Lexed<'a> {
    fn of(src: &'a str) -> Self {
        let b = src.as_bytes();
        let (mut strings, mut chars) = (Vec::new(), Vec::new());
        let mut i = 0;
        while i < b.len() {
            let word_before = i > 0 && (b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_');
            match b[i] {
                b'r' | b'b' if !word_before => {
                    let mut j = i + 1;
                    if b[i] == b'b' && b.get(j) == Some(&b'r') {
                        j += 1;
                    }
                    let raw = b[j - 1] == b'r';
                    let hashes = b[j..].iter().take_while(|&&c| c == b'#').count();
                    if b.get(j + hashes) == Some(&b'"') && (raw || hashes == 0) {
                        let end = if raw {
                            let close = format!("\"{}", "#".repeat(hashes));
                            src[j + hashes + 1..]
                                .find(&close)
                                .map_or(b.len(), |k| j + hashes + 1 + k + close.len())
                        } else {
                            Self::quoted_end(b, j)
                        };
                        strings.push((i, end));
                        i = end;
                        continue;
                    }
                    i += 1;
                }
                b'"' => {
                    let end = Self::quoted_end(b, i);
                    strings.push((i, end));
                    i = end;
                }
                b'\'' => {
                    // a char literal ('x', '\n', '\u{..}'); else a lifetime
                    let end = if b.get(i + 1) == Some(&b'\\') {
                        b[i + 2..]
                            .iter()
                            .position(|&c| c == b'\'')
                            .map(|k| i + 2 + k + 1)
                    } else {
                        src[i + 1..]
                            .chars()
                            .next()
                            .map(|c| i + 1 + c.len_utf8())
                            .filter(|&k| b.get(k) == Some(&b'\''))
                            .map(|k| k + 1)
                    };
                    match end {
                        Some(e) => {
                            chars.push((i, e));
                            i = e;
                        }
                        None => i += 1,
                    }
                }
                _ => i += 1,
            }
        }
        let ends = strings.iter().chain(&chars).copied().collect();
        Lexed {
            src,
            strings,
            chars,
            ends,
        }
    }

    /// Past the closing quote of the plain string whose opening quote is at `open`.
    fn quoted_end(b: &[u8], open: usize) -> usize {
        let mut j = open + 1;
        while j < b.len() {
            match b[j] {
                b'\\' => j += 2,
                b'"' => return j + 1,
                _ => j += 1,
            }
        }
        b.len()
    }

    fn in_literal(&self, at: usize) -> bool {
        self.strings
            .iter()
            .chain(&self.chars)
            .any(|&(a, b)| a <= at && at < b)
    }

    /// The bracket closing the one just before `after` (any of `(`, `[`, `{`), with
    /// the literals skipped.
    fn closing(&self, after: usize) -> Option<usize> {
        let mut depth = 1usize;
        let b = self.src.as_bytes();
        let mut i = after;
        while i < b.len() {
            if let Some(&end) = self.ends.get(&i) {
                i = end;
                continue;
            }
            match b[i] {
                b'(' | b'[' | b'{' => depth += 1,
                b')' | b']' | b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(i);
                    }
                }
                _ => {}
            }
            i += 1;
        }
        None
    }
}

#[cfg(test)]
#[path = "check_tests.rs"]
mod tests;
