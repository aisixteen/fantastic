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
    assert_eq!(text_calls(src), [("a", vec!["v", "w"]), ("b", vec![])]);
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
    let t: &'static Texts = Box::leak(Box::new(Texts::new(
        "@@ a\n{v}\n@@ c\n{w} {{x}}\n@@ d\nnever\n",
    )));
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

#[test]
fn prose_literals_reads_only_what_a_model_may_read() {
    let dir = std::env::temp_dir().join(format!("prose-literals-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("tests")).unwrap();
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    std::fs::write(
        dir.join("a.rs"),
        "fn f() -> Value {\n\
         \x20   let q = '\"'; let l: &'static str = \"x\";\n\
         \x20   eprintln!(\"a log line {}\", g(\"seen nowhere\"));\n\
         \x20   v.expect(\"never in a reply\");\n\
         \x20   assert_eq!(a, \"an assert text\");\n\
         \x20   // \"a comment line\"\n\
         \x20   lacks(|| format!(\"holds no call {} on\", x));\n\
         \x20   Err(r#\"a raw \"quoted\" text\"#);\n\
         \x20   Err(\"joined \\\n\
         \x20        over lines\")\n\
         }\n\
         #[doc = \"an attribute text\"]\n\
         #[cfg(test)]\n\
         mod tests { fn t() { Err(\"a test text\"); } }\n\
         #[cfg(test)]\n\
         fn helper() { Err(\"a test helper\"); }\n\
         fn g() { not_allowed(\"v\", \"after the tests\", \"x\") }\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("sub/b.rs"),
        "fn h() { Err(\"in a skipped file\") }",
    )
    .unwrap();
    std::fs::write(
        dir.join("a_tests.rs"),
        "fn t() { Err(\"in a test file\"); }",
    )
    .unwrap();
    std::fs::write(
        dir.join("tests/c.rs"),
        "fn t() { Err(\"in a test folder\"); }",
    )
    .unwrap();
    let found = prose_literals(&dir, &["sub/b.rs"]);
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(
        found,
        [
            "a.rs: holds no call {} on",
            "a.rs: a raw \"quoted\" text",
            "a.rs: joined over lines",
            "a.rs: after the tests",
        ]
    );
}

/// A literal over several lines is ONE finding, its line breaks written `\n`.
#[test]
fn a_literal_over_lines_is_one_finding() {
    let dir = std::env::temp_dir().join(format!("prose-lines-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("a.rs"),
        "fn f() -> &'static str { r#\"first line\nsecond line\"# }",
    )
    .unwrap();
    let found = prose_literals(&dir, &[]);
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(found, ["a.rs: first line\\nsecond line"]);
}

/// The prose the kernel's code still builds for a reply, one `<path>: <literal>` a
/// line (`#` lines are notes): the debt of #760 item 4. A literal that is not on it
/// fails [`no_new_prose_stays_in_the_kernel_code`]; so does a line whose literal has
/// left the code.
const PROSE_IN_CODE: &str = include_str!("prose_in_code.txt");

/// The kernel files whose prose no model reads: the checks themselves, the test
/// support, and the resource file reader (its errors are panics of a bad file).
const NO_MODEL_READS: [&str; 4] = [
    "refusal/check.rs",
    "test_support.rs",
    "test_support/arguments.rs",
    "texts.rs",
];

/// THE GENERIC CHECK on the kernel (#760): no prose a model may read is built from a
/// literal in the kernel's code beyond the listed debt. New prose goes in
/// `refusal/res/refusals.txt` and is read with `refusal::text`.
#[test]
fn no_new_prose_stays_in_the_kernel_code() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let problems = prose_debt_problems(
        &root,
        &NO_MODEL_READS,
        PROSE_IN_CODE,
        "refusal/prose_in_code.txt",
    );
    assert!(problems.is_empty(), "{problems:#?}");
}

/// The gate's denials are on the kernel's texts: none of their words is a literal
/// in the code that builds them.
#[test]
fn the_gate_denials_build_no_prose_in_code() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let found = prose_literals(&root, &NO_MODEL_READS);
    let stray: Vec<_> = found
        .iter()
        .filter(|f| {
            f.starts_with("send/gate.rs: ")
                || f.starts_with("send/kernel_verbs.rs: ")
                || f.contains("holds no create")
                || f.contains("holds no delete")
                || f.contains("do not hold it")
        })
        .collect();
    assert!(stray.is_empty(), "{stray:#?}");
}

/// THE GENERIC CHECK on every other crate (#760): the crates under `crates/` and
/// `crates/bundles/` beside this one, the terminal UI's bundles (`src/tui/bundles`), the
/// crates it shares (`src/tui/crates`) and the terminal UI itself (`src/tui/src`), each held
/// to its own list in
/// `refusal/prose_debt/<crate>.txt` (no list: nothing is owed). Skipped when the
/// crates are not beside this one (a packaged copy of the kernel).
#[test]
fn no_new_prose_stays_in_any_crate() {
    let here = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let crates = here.join("..");
    let tui = here.join("../../../../tui");
    let mut problems = Vec::new();
    let mut checked = 0;
    let mut found = Vec::new();
    for dir in [
        crates.clone(),
        crates.join("bundles"),
        tui.join("bundles"),
        tui.join("crates"),
    ] {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries {
            let krate = entry.expect("dir entry").path();
            let name = krate
                .file_name()
                .expect("a crate dir")
                .to_string_lossy()
                .into_owned();
            found.push((name, krate));
        }
    }
    // the shell's own crate is the folder that holds its bundles
    found.push(("fantastic-tui".to_string(), tui));
    found.sort();
    for (name, krate) in found {
        let src = krate.join("src");
        if name == "fantastic-kernel" || !src.is_dir() {
            continue;
        }
        let debt_file = here
            .join("src/refusal/prose_debt")
            .join(format!("{name}.txt"));
        let debt = std::fs::read_to_string(&debt_file).unwrap_or_default();
        checked += 1;
        problems.extend(
            prose_debt_problems(&src, &[], &debt, &format!("refusal/prose_debt/{name}.txt"))
                .into_iter()
                .map(|p| format!("{name}: {p}")),
        );
    }
    assert!(
        problems.is_empty(),
        "{checked} crates checked: {problems:#?}"
    );
}
