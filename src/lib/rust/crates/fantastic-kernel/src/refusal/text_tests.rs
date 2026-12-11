//! The resource file format of refusal texts: parse, refusals on load, fill.

use super::*;

#[test]
fn parse_reads_keys_and_texts_byte_for_byte() {
    let t = Texts::parse("# c\n\na = x — {v}: {w} y\nb.hint = {\"k\": 1} {z}\n").unwrap();
    assert_eq!(t.keys().collect::<Vec<_>>(), ["a", "b.hint"]);
    assert_eq!(t.fill("a", &[("w", "W"), ("v", "V")]), "x — V: W y");
    // A brace that does not open a parameter name is a literal.
    assert_eq!(t.fill("b.hint", &[("z", "Z")]), "{\"k\": 1} Z");
    assert_eq!(t.params("a").unwrap(), ["v", "w"]);
}

#[test]
fn fill_is_one_pass() {
    let t = Texts::parse("a = {v}{w}").unwrap();
    assert_eq!(t.fill("a", &[("v", "{w}"), ("w", "!")]), "{w}!");
}

#[test]
fn escapes_are_a_line_break_and_a_backslash() {
    let t = Texts::parse("a = x\\ny\\\\n").unwrap();
    assert_eq!(t.fill("a", &[]), "x\ny\\n");
}

#[test]
fn a_crlf_line_end_is_not_part_of_the_text() {
    let t = Texts::parse("a = x \r\nb = y\r\n").unwrap();
    assert_eq!(t.fill("a", &[]), "x ");
    assert_eq!(t.fill("b", &[]), "y");
}

#[test]
fn parse_refuses_a_bad_file() {
    for (src, why) in [
        ("a", "line 1: not `key = text`"),
        ("a=b", "line 1: not `key = text`"),
        (" = b", "line 1: bad key \"\""),
        ("A = b", "line 1: bad key \"A\""),
        ("a b = c", "line 1: bad key \"a b\""),
        ("a = ", "line 1: key \"a\" has an empty text"),
        ("a = x\n# c\na = y", "line 3: duplicate key \"a\""),
        ("a = x\\t", "line 1: key \"a\" has a backslash that is not \\n or \\\\"),
        ("a = x\\", "line 1: key \"a\" has a backslash that is not \\n or \\\\"),
    ] {
        assert_eq!(Texts::parse(src).unwrap_err(), why, "{src:?}");
    }
}

#[test]
#[should_panic(expected = "resource file f: line 1: not `key = text`")]
fn load_panics_with_the_file_name() {
    let _ = Texts::load("f", "nope");
}

#[test]
#[should_panic(expected = "no refusal text \"b\"")]
fn an_unknown_key_is_a_programming_error() {
    let _ = Texts::parse("a = x").unwrap().fill("b", &[]);
}

#[test]
#[should_panic(expected = "no value for {v}")]
fn a_missing_parameter_is_a_programming_error() {
    let _ = Texts::parse("a = {v}").unwrap().fill("a", &[]);
}

#[test]
#[should_panic(expected = "has no {w}")]
fn an_extra_parameter_is_a_programming_error() {
    let _ = Texts::parse("a = {v}").unwrap().fill("a", &[("v", "1"), ("w", "2")]);
}

#[test]
fn text_calls_reads_keys_and_names() {
    let src = "x(text(\"a\", &[(\"v\", f(\"q\")), (\n \"w\", &y[0])]));\n\
               \"text(\";\n\
               context(\"no\");\n\
               crate::refusal::text(\n    \"b\",\n    &[],\n);";
    assert_eq!(
        text_calls(src),
        [("a", vec!["v", "w"]), ("b", vec![])]
    );
}

#[test]
fn check_sources_names_each_problem() {
    let dir = std::env::temp_dir().join(format!("refusal-texts-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("a.rs"),
        "text(\"a\", &[(\"v\", x)]); text(\"b\", &[]); text(\"c\", &[(\"z\", x)]);",
    )
    .unwrap();
    let t = Texts::parse("a = {v}\nc = {w}\nd = never").unwrap();
    let mut problems = t.check_sources(&dir);
    std::fs::remove_dir_all(&dir).unwrap();
    problems.sort();
    let p = dir.join("a.rs").display().to_string();
    assert_eq!(
        problems,
        [
            format!("{p}: \"c\" takes [\"w\"], called with [\"z\"]"),
            format!("{p}: no text \"b\""),
            format!("{}: text \"d\" is never used", dir.display()),
        ]
    );
}

/// The kernel's own file loads, and every kernel call names a key it holds with
/// exactly its parameters.
#[test]
fn the_kernel_texts_match_their_calls() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let problems = super::super::TEXTS.check_sources(&root);
    assert!(problems.is_empty(), "{problems:#?}");
}
