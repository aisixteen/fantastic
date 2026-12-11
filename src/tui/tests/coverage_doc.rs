//! docs/coverage.md maps every closed issue to the tests that prove it (#351).
//! These tests keep the map honest: the table is there, every status is one of the
//! status key's words, a `missing` row has a line in the gap list, and every unit test
//! and e2e folder the table names still exists, so a renamed or deleted test cannot go
//! unnoticed.

use std::fs;
use std::path::PathBuf;

const HEADER: &str = "| issue | behaviour | closing PR(s) | unit tests | e2e | status |";
const STATUSES: [&str; 5] = [
    "covered",
    "units only",
    "e2e only",
    "missing",
    "not on main",
];
/// The two e2e trees: the harness's own and the canvas page's.
const E2E_ROOTS: [&str; 2] = ["e2e/tests/", "src/tui/e2e/tests/"];

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn doc() -> String {
    fs::read_to_string(root().join("docs/coverage.md")).expect("docs/coverage.md must exist")
}

/// The lines under `## {heading}`, up to the next `## ` heading.
fn section<'a>(text: &'a str, heading: &str) -> Vec<&'a str> {
    let head = format!("## {heading}");
    let mut lines = text.lines().skip_while(|l| l.trim_end() != head);
    assert!(
        lines.next().is_some(),
        "docs/coverage.md has no `{head}` section"
    );
    lines.take_while(|l| !l.starts_with("## ")).collect()
}

/// A table line's cells, split on the pipes that are not escaped (`\|` is a pipe
/// inside a cell), trimmed, with `\|` read back as `|`.
fn cells(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cell = String::new();
    let mut chars = line.trim().chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&'|') => {
                cell.push('|');
                chars.next();
            }
            '|' => out.push(std::mem::take(&mut cell)),
            _ => cell.push(c),
        }
    }
    out.push(cell);
    // the text before the first pipe and after the last one is not a cell
    out.remove(0);
    out.pop();
    out.into_iter().map(|c| c.trim().to_string()).collect()
}

/// The rows of a section's table: the lines that start with `| #`.
fn rows(lines: &[&str]) -> Vec<Vec<String>> {
    lines
        .iter()
        .filter(|l| l.starts_with("| #"))
        .map(|l| cells(l))
        .collect()
}

/// The rows of the closed-issues table: issue, behaviour, closing PRs, unit tests,
/// e2e, status.
fn issue_rows(text: &str) -> Vec<Vec<String>> {
    let rows = rows(&section(text, "Closed issues"));
    for row in &rows {
        assert_eq!(row.len(), 6, "row must have six cells: {row:?}");
    }
    rows
}

/// The text between backticks in a cell.
fn code_spans(cell: &str) -> Vec<&str> {
    cell.split('`').skip(1).step_by(2).collect()
}

#[test]
fn coverage_doc_has_the_closed_issues_table() {
    let text = doc();
    assert!(
        section(&text, "Closed issues").contains(&HEADER),
        "the closed issues section lacks the table header `{HEADER}`"
    );
    let rows = issue_rows(&text);
    assert!(!rows.is_empty(), "the table has no issue rows");
    for row in &rows {
        let n = row[0].strip_prefix('#').unwrap_or("");
        assert!(
            !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()),
            "`{}` is not an issue number like #351",
            row[0]
        );
    }
}

#[test]
fn every_status_is_known_and_a_missing_row_is_in_the_gap_list() {
    let text = doc();
    let gaps = rows(&section(&text, "Gap list"));
    for row in issue_rows(&text) {
        let status = row[5].as_str();
        assert!(
            STATUSES.contains(&status),
            "{}: status `{status}` is not one of {STATUSES:?}",
            row[0]
        );
        if status == "missing" {
            let gap = gaps.iter().find(|g| g.first() == Some(&row[0]));
            assert!(
                gap.is_some(),
                "{} is `missing` but the gap list has no row for it",
                row[0]
            );
            let reason = gap.and_then(|g| g.get(2)).map_or("", String::as_str);
            assert!(
                !reason.is_empty(),
                "{}: its gap list row does not say why it is missing",
                row[0]
            );
        }
    }
}

#[test]
fn named_unit_tests_exist() {
    let mut seen = 0;
    for row in issue_rows(&doc()) {
        for part in row[3].split("<br>").map(str::trim) {
            let more = part
                .strip_prefix('+')
                .and_then(|p| p.strip_suffix(" more in the same PR(s)"))
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
            if part == "none found" || part == "n/a" || more {
                continue;
            }
            // `name` in `path`
            let (name, file) = part
                .strip_prefix('`')
                .and_then(|p| p.strip_suffix('`'))
                .and_then(|p| p.rsplit_once("` in `"))
                .unwrap_or_else(|| {
                    panic!(
                        "{}: `{part}` is not a test named as `name` in `path`",
                        row[0]
                    )
                });
            seen += 1;
            let text = fs::read_to_string(root().join(file))
                .unwrap_or_else(|_| panic!("{} cites `{name}`, but {file} is missing", row[0]));
            // Rust tests are functions; TS tests are named by a string literal.
            let found = if file.ends_with(".rs") {
                text.contains(&format!("fn {name}("))
            } else {
                ['\'', '"', '`']
                    .iter()
                    .any(|q| text.contains(&format!("{q}{name}{q}")))
            };
            assert!(found, "{} cites `{name}`, which is not in {file}", row[0]);
        }
    }
    assert!(seen > 0, "the table cites no unit test");
}

#[test]
fn named_e2e_tests_exist() {
    let mut seen = 0;
    for row in issue_rows(&doc()) {
        for span in code_spans(&row[4]) {
            seen += 1;
            // <root><group>/E<n>_<name>, a folder holding the test's test.yaml
            let rest = E2E_ROOTS
                .iter()
                .find_map(|r| span.strip_prefix(r))
                .unwrap_or_else(|| {
                    panic!(
                        "{} cites `{span}`, which is under neither of {E2E_ROOTS:?}",
                        row[0]
                    )
                });
            let id = rest.split_once('/').map_or("", |(_, id)| id);
            assert!(
                !rest.starts_with('/') && id.starts_with('E') && !id.contains('/'),
                "{} cites `{span}`, which is not a <group>/E<n>_<name> folder",
                row[0]
            );
            assert!(
                root().join(span).join("test.yaml").is_file(),
                "{} cites `{span}`, which is not an e2e test folder in the repo",
                row[0]
            );
        }
    }
    assert!(seen > 0, "the table cites no e2e test");
}
