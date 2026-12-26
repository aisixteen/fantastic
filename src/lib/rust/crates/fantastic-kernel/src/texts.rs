//! TEXT RESOURCES (#760) — the model-visible text of a crate, kept in a resource
//! file the crate embeds, and looked up by key. Code names keys; the file holds the
//! text.
//!
//! The file format: an entry starts with a line `@@ <key>`; its text is every line
//! after it up to the next `@@ ` line, without the empty lines that end it. A key is
//! one word of no whitespace and is not repeated. Nothing but empty lines comes
//! before the first entry, and the file has no carriage return.
//!
//! A text is used two ways. [`Texts::text`] gives it as written (a schema
//! description). [`Texts::render`] reads it as a TEMPLATE: `{name}` is the parameter
//! `name`, `{{` and `}}` are a literal brace, and any other brace refuses the render.

use std::collections::BTreeMap;
use std::sync::OnceLock;

/// The entries of one resource file, parsed and checked on first use.
pub struct Texts {
    source: &'static str,
    entries: OnceLock<BTreeMap<&'static str, &'static str>>,
}

impl Texts {
    /// The resource file `source` (an `include_str!` of it). Nothing is read until a
    /// first lookup.
    #[must_use]
    pub const fn new(source: &'static str) -> Self {
        Texts {
            source,
            entries: OnceLock::new(),
        }
    }

    fn entries(&self) -> &BTreeMap<&'static str, &'static str> {
        self.entries.get_or_init(|| match parse(self.source) {
            Ok(m) => m,
            Err(why) => panic!("resource file: {why}"),
        })
    }

    /// The text of `key`, when the file has it.
    ///
    /// # Panics
    /// When the file is malformed ([`parse`]).
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&'static str> {
        self.entries().get(key).copied()
    }

    /// The text of `key`.
    ///
    /// # Panics
    /// When the file has no `key` (code names a key the file lacks), or the file is
    /// malformed.
    #[must_use]
    pub fn text(&self, key: &str) -> &'static str {
        self.get(key)
            .unwrap_or_else(|| panic!("resource file has no key {key:?}"))
    }

    /// Every key of the file, in order.
    ///
    /// # Panics
    /// When the file is malformed.
    pub fn keys(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.entries().keys().copied()
    }

    /// The template `key` with each `{name}` replaced by the value of the parameter
    /// `name` in `params`.
    ///
    /// # Panics
    /// When the file has no `key`, the template names a parameter `params` lacks, or
    /// it has a brace that is neither `{name}`, `{{` nor `}}`.
    #[must_use]
    pub fn render(&self, key: &str, params: &[(&str, &str)]) -> String {
        match fill(self.text(key), params) {
            Ok(s) => s,
            Err(why) => panic!("resource template {key:?}: {why}"),
        }
    }
}

/// The entries of a resource file's `source`, or why it is malformed.
///
/// # Errors
/// Text before the first entry, an empty or repeated key, a key with whitespace in
/// it, or a carriage return.
pub fn parse(source: &'static str) -> Result<BTreeMap<&'static str, &'static str>, String> {
    if source.contains('\r') {
        return Err("a carriage return".to_string());
    }
    let mut out = BTreeMap::new();
    // (key, byte offset where its text starts)
    let mut open: Option<(&'static str, usize)> = None;
    let mut offset = 0usize;
    for line in source.split_inclusive('\n') {
        let bare = line.strip_suffix('\n').unwrap_or(line);
        if let Some(key) = bare.strip_prefix("@@ ") {
            if let Some((k, start)) = open.take() {
                close(&mut out, k, &source[start..offset])?;
            }
            if key.is_empty() || key.chars().any(char::is_whitespace) {
                return Err(format!("a bad key line {bare:?}"));
            }
            open = Some((key, offset + line.len()));
        } else if open.is_none() && !bare.is_empty() {
            return Err(format!("text before the first entry: {bare:?}"));
        }
        offset += line.len();
    }
    if let Some((k, start)) = open {
        close(&mut out, k, &source[start..])?;
    }
    Ok(out)
}

fn close(
    out: &mut BTreeMap<&'static str, &'static str>,
    key: &'static str,
    body: &'static str,
) -> Result<(), String> {
    let text = body.trim_end_matches('\n');
    if out.insert(key, text).is_some() {
        return Err(format!("the key {key:?} twice"));
    }
    Ok(())
}

/// `template` with its parameters filled in, or why it cannot be.
fn fill(template: &str, params: &[(&str, &str)]) -> Result<String, String> {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(i) = rest.find(['{', '}']) {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        if tail.starts_with("{{") || tail.starts_with("}}") {
            out.push_str(&tail[..1]);
            rest = &tail[2..];
            continue;
        }
        if tail.starts_with('}') {
            return Err("a lone }".to_string());
        }
        let Some(end) = tail.find('}') else {
            return Err("a { with no }".to_string());
        };
        let name = &tail[1..end];
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err(format!(
                "a brace that names no parameter: {:?}",
                &tail[..=end]
            ));
        }
        let Some((_, value)) = params.iter().find(|(n, _)| *n == name) else {
            return Err(format!("no parameter {name:?}"));
        };
        out.push_str(value);
        rest = &tail[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entry_is_the_lines_up_to_the_next_key_without_its_closing_empty_lines() {
        let m = parse("\n@@ a\none\n\ntwo\n\n\n@@ b\n@@ c\n  three\n").unwrap();
        assert_eq!(m["a"], "one\n\ntwo");
        assert_eq!(m["b"], "");
        assert_eq!(m["c"], "  three");
        assert_eq!(parse("@@ a\nx").unwrap()["a"], "x");
    }

    #[test]
    fn a_malformed_file_is_refused() {
        assert!(parse("text\n@@ a\nx\n").is_err());
        assert!(parse("@@ a\nx\n@@ a\ny\n").is_err());
        assert!(parse("@@ \nx\n").is_err());
        assert!(parse("@@ a b\nx\n").is_err());
        assert!(parse("@@ a\r\nx\n").is_err());
    }

    #[test]
    fn a_template_fills_its_parameters_and_keeps_escaped_braces() {
        let p = [("verb", "read"), ("n", "3")];
        assert_eq!(fill("{verb}: at most {n}", &p).unwrap(), "read: at most 3");
        assert_eq!(fill("a list of {{name}}", &p).unwrap(), "a list of {name}");
        assert_eq!(fill("{verb}}}", &p).unwrap(), "read}");
        assert!(fill("{missing}", &p).is_err());
        assert!(fill("{name, x}", &p).is_err());
        assert!(fill("lone }", &p).is_err());
        assert!(fill("open {", &p).is_err());
    }

    #[test]
    #[should_panic(expected = "resource file: text before the first entry: \"stray\"")]
    fn a_malformed_file_stops_its_first_lookup_and_says_why() {
        static BAD: Texts = Texts::new("stray\n@@ a\nx\n");
        let _ = BAD.get("a");
    }

    #[test]
    #[should_panic(expected = "resource template \"a\": no parameter \"who\"")]
    fn a_text_rendered_without_its_parameter_names_the_text_and_the_parameter() {
        static T: Texts = Texts::new("@@ a\nhello {who}\n");
        let _ = T.render("a", &[("whom", "you")]);
    }
}
