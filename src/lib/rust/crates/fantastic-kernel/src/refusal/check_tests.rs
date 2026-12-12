//! The source checks of a resource file of refusal texts.

use super::*;

#[test]
fn params_of_reads_names_and_skips_escaped_braces() {
    assert_eq!(params_of("{a}: {{b}} {c} }}"), ["a", "c"]);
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
    let t: &'static Texts = Box::leak(Box::new(Texts::new("@@ a\n{v}\n@@ c\n{w} {{x}}\n@@ d\nnever\n")));
    let mut problems = check_sources(t, &dir);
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
    let problems = check_sources(&super::super::TEXTS, &root);
    assert!(problems.is_empty(), "{problems:#?}");
}

#[test]
fn inline_prose_finds_a_sentence_in_an_error_call_outside_the_tests() {
    let dir = std::env::temp_dir().join(format!("refusal-prose-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("tests")).unwrap();
    std::fs::write(
        dir.join("a.rs"),
        "fn f() { refusal::bad(\"v\", \"x\", \"a number\"); g(\"two words\"); \
         Err(format!(\"{a}/{b}\")); Err(text(\"k\", &[])); feedback(\"two words\"); }\n\
         // refusal(\"in comment\")\n",
    )
    .unwrap();
    std::fs::write(dir.join("tests.rs"), "fn t() { Err(\"in a test\"); }").unwrap();
    std::fs::write(dir.join("tests/b.rs"), "fn t() { Err(\"in a test\"); }").unwrap();
    let problems = inline_prose(&dir);
    std::fs::remove_dir_all(&dir).unwrap();
    let p = dir.join("a.rs").display().to_string();
    assert_eq!(problems, [format!("{p}: \"a number\"")]);
}
