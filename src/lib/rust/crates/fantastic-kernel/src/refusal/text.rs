//! The refusal and error prose of one crate, read from that crate's resource file
//! (#760 item 4).
//!
//! A resource file is UTF-8 text, one entry per line:
//!
//! ```text
//! # a comment line
//! missing_arg = {verb}: {arg} required
//! ```
//!
//! The key is everything before the first ` = `; the text is everything after it,
//! up to the line end, byte for byte, except two escapes: `\n` is a line break and
//! `\\` is one backslash. A line that is empty or starts with `#` is skipped. In a
//! text, `{name}` with `name` of `a-z`, `0-9` and `_` (starting with a letter) is a
//! parameter; any other `{` is a literal brace.
//!
//! [`Texts::parse`] refuses a file with a line that is not an entry, an empty key, a
//! key outside `a-z`, `0-9`, `_` and `.`, a duplicate key, an empty text, or a
//! backslash that starts neither escape.
//! [`Texts::fill`] panics on a key the file does not hold, and on parameters that are
//! not exactly the text's own: both are programming errors, as an unknown refusal
//! code is.

use std::collections::BTreeMap;

/// One crate's refusal and error texts, keyed.
#[derive(Debug)]
pub struct Texts {
    entries: BTreeMap<String, String>,
}

impl Texts {
    /// Parse a resource file; `Err` names the first bad line (1-based) and why.
    pub fn parse(src: &str) -> Result<Texts, String> {
        let mut entries = BTreeMap::new();
        for (i, raw) in src.split('\n').enumerate() {
            let line = raw.strip_suffix('\r').unwrap_or(raw);
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let n = i + 1;
            let Some((key, text)) = line.split_once(" = ") else {
                return Err(format!("line {n}: not `key = text`"));
            };
            if key.is_empty()
                || !key
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'.')
            {
                return Err(format!("line {n}: bad key {key:?}"));
            }
            if text.is_empty() {
                return Err(format!("line {n}: key {key:?} has an empty text"));
            }
            let Some(text) = unescape(text) else {
                return Err(format!("line {n}: key {key:?} has a backslash that is not \\n or \\\\"));
            };
            if entries.insert(key.to_string(), text).is_some() {
                return Err(format!("line {n}: duplicate key {key:?}"));
            }
        }
        Ok(Texts { entries })
    }

    /// [`Texts::parse`], panicking with `name` and the parse error on a bad file.
    #[must_use]
    pub fn load(name: &str, src: &str) -> Texts {
        Texts::parse(src).unwrap_or_else(|e| panic!("resource file {name}: {e}"))
    }

    /// The text of `key` with each parameter replaced by its value, in one pass (a
    /// value is never scanned again).
    ///
    /// # Panics
    /// On a key the file does not hold, a parameter the text names that `params`
    /// lacks, or a `params` name the text does not hold.
    #[must_use]
    pub fn fill(&self, key: &str, params: &[(&str, &str)]) -> String {
        let Some(template) = self.entries.get(key) else {
            panic!("no refusal text {key:?}");
        };
        let mut used = vec![false; params.len()];
        let mut out = String::with_capacity(template.len());
        let mut rest = template.as_str();
        while let Some(i) = rest.find('{') {
            out.push_str(&rest[..i]);
            let tail = &rest[i + 1..];
            match param_at(tail) {
                Some(name) => {
                    let Some(at) = params.iter().position(|(k, _)| *k == name) else {
                        panic!("refusal text {key:?}: no value for {{{name}}}");
                    };
                    used[at] = true;
                    out.push_str(params[at].1);
                    rest = &tail[name.len() + 1..];
                }
                None => {
                    out.push('{');
                    rest = tail;
                }
            }
        }
        out.push_str(rest);
        if let Some(at) = used.iter().position(|u| !u) {
            panic!("refusal text {key:?} has no {{{}}}", params[at].0);
        }
        out
    }

    /// The keys, in order.
    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.entries.keys().map(String::as_str)
    }

    /// The parameter names of `key`'s text, in order of appearance, or `None` when the
    /// file does not hold `key`.
    #[must_use]
    pub fn params(&self, key: &str) -> Option<Vec<&str>> {
        let template = self.entries.get(key)?;
        let mut names = Vec::new();
        let mut rest = template.as_str();
        while let Some(i) = rest.find('{') {
            let tail = &rest[i + 1..];
            match param_at(tail) {
                Some(name) => {
                    names.push(name);
                    rest = &tail[name.len() + 1..];
                }
                None => rest = tail,
            }
        }
        Some(names)
    }

    /// Every call of a `text` function with a literal key in the `.rs` files under
    /// `root` checked against this file: the key is held and the names are exactly its
    /// text's parameters; then every key is used by some call. Each problem is one
    /// line, `path: why`.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn check_sources(&self, root: &std::path::Path) -> Vec<String> {
        let mut problems = Vec::new();
        let mut used = std::collections::BTreeSet::new();
        let mut files = vec![root.to_path_buf()];
        while let Some(path) = files.pop() {
            if path.is_dir() {
                for entry in std::fs::read_dir(&path).expect("read_dir") {
                    files.push(entry.expect("dir entry").path());
                }
                continue;
            }
            if path.extension().and_then(|e| e.to_str()) != Some("rs") {
                continue;
            }
            let src = std::fs::read_to_string(&path).expect("read source");
            for (key, names) in text_calls(&src) {
                used.insert(key.to_string());
                match self.params(key) {
                    None => problems.push(format!("{}: no text {key:?}", path.display())),
                    Some(mut want) => {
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
        for key in self.keys() {
            if !used.contains(key) {
                problems.push(format!("{}: text {key:?} is never used", root.display()));
            }
        }
        problems
    }
}

/// The calls of a `text` function in `src`: each literal key with the literal names of
/// its parameter list. A call is `text` and an opening parenthesis after a character
/// that cannot end an identifier or a string, with a string literal first (after any
/// whitespace); a parameter is a parenthesis, then a string literal and a comma.
#[cfg(any(test, feature = "test-support"))]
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

/// `text` with `\n` read as a line break and `\\` as one backslash; `None` on any
/// other backslash.
fn unescape(text: &str) -> Option<String> {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('\\') => out.push('\\'),
            _ => return None,
        }
    }
    Some(out)
}

/// The parameter name at the start of `tail` (the text just after a `{`) when `tail`
/// opens with `name}`.
fn param_at(tail: &str) -> Option<&str> {
    let end = tail.find('}')?;
    let name = &tail[..end];
    let mut bytes = name.bytes();
    let first = bytes.next()?;
    (first.is_ascii_lowercase()
        && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'))
    .then_some(name)
}

#[cfg(test)]
#[path = "text_tests.rs"]
mod tests;
