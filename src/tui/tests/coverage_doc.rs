//! docs/coverage.md maps every closed issue to the tests that prove it (#351).
//! These tests keep the map honest: every row has a known status, a `missing`
//! row has a line in the gap list, and every test file, test name and e2e
//! folder the table names exists in the repo.

use std::fs;
use std::path::PathBuf;

const HEADER: &str = "| issue | behaviour | closing PR(s) | unit tests | e2e | status |";
const STATUSES: [&str; 6] = [
    "covered",
    "units only",
    "e2e only",
    "missing",
    "not on main",
    "owner-accepted",
];

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn doc() -> String {
    fs::read_to_string(root().join("docs/coverage.md")).expect("docs/coverage.md must exist")
}

/// The lines of the `## <title>` section, up to the next `## ` heading.
fn section<'a>(text: &'a str, title: &str) -> Vec<&'a str> {
    let head = format!("## {title}");
    text.lines()
        .skip_while(|l| *l != head)
        .skip(1)
        .take_while(|l| !l.starts_with("## "))
        .collect()
}

/// The rows of the closed-issues table as cells: issue, behaviour, PRs, units, e2e, status.
fn rows(text: &str) -> Vec<Vec<String>> {
    let lines = section(text, "Closed issues");
    assert!(lines.contains(&HEADER), "the closed-issues table lacks the header `{HEADER}`");
    lines
        .into_iter()
        .filter(|l| l.starts_with("| #"))
        .map(|l| {
            l.trim()
                .trim_matches('|')
                .split(" | ")
                .map(|c| c.trim().to_string())
                .collect()
        })
        .collect()
}

/// The text between backticks in a cell.
fn code_spans(cell: &str) -> Vec<&str> {
    cell.split('`').skip(1).step_by(2).collect()
}

#[test]
fn every_row_has_a_known_status_none_is_missing_and_an_accepted_row_has_a_gap_line() {
    let text = doc();
    let all = rows(&text);
    assert!(!all.is_empty(), "the table has no issue rows");
    let gaps = section(&text, "Gap list");
    for row in &all {
        assert_eq!(row.len(), 6, "a row must have six cells: {row:?}");
        let status = row[5].as_str();
        assert!(
            STATUSES.contains(&status),
            "{}: status `{status}` is not one of {STATUSES:?}",
            row[0]
        );
        assert_ne!(
            status, "missing",
            "{} is a closed issue whose row says `missing`: write its test, or the owner accepts the gap (`owner-accepted`, with a gap line)",
            row[0]
        );
        if status == "owner-accepted" {
            let gap = format!("| {} |", row[0]);
            assert!(
                gaps.iter().any(|l| l.starts_with(&gap)),
                "{} is `owner-accepted` but the gap list has no row giving the reason",
                row[0]
            );
        }
    }
}

#[test]
fn every_gap_line_belongs_to_an_owner_accepted_row() {
    let text = doc();
    let all = rows(&text);
    for line in section(&text, "Gap list").into_iter().filter(|l| l.starts_with("| #")) {
        let issue = line.trim_start_matches("| ").split(' ').next().unwrap_or("");
        assert!(
            all.iter().any(|r| r[0] == issue && r[5] == "owner-accepted"),
            "the gap list names {issue}, whose row is not `owner-accepted`"
        );
    }
}

#[test]
fn named_unit_tests_exist() {
    let mut seen = 0;
    let mut bad = Vec::new();
    for row in rows(&doc()) {
        for entry in row[3].split("<br>") {
            // An entry is "`name` in `path`"; "+N more" and "n/a" entries name nothing.
            let spans = code_spans(entry);
            let [name, file] = spans[..] else { continue };
            seen += 1;
            match fs::read_to_string(root().join(file)) {
                Err(_) => bad.push(format!("{} cites `{name}`, but {file} does not exist", row[0])),
                Ok(text) if !text.contains(name) => {
                    bad.push(format!("{} cites `{name}`, which is not in {file}", row[0]))
                }
                Ok(_) => {}
            }
        }
    }
    assert!(seen > 0, "the table cites no unit test");
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn named_e2e_folders_exist() {
    let mut seen = 0;
    for row in rows(&doc()) {
        for span in code_spans(&row[4]) {
            seen += 1;
            assert!(
                root().join(span).is_dir(),
                "{} cites `{span}`, which is not a folder in the repo",
                row[0]
            );
        }
    }
    assert!(seen > 0, "the table cites no e2e folder");
}

/// A `units only` row says why no e2e is named: one is owed (user-visible behaviour),
/// the behaviour is a kernel or library one, or the change was too wide for one folder.
#[test]
fn a_units_only_row_says_why_it_has_no_e2e() {
    let ok = ["deferred to the e2e phase", "n/a (", "bulk change touched"];
    for row in rows(&doc()).iter().filter(|r| r[5] == "units only") {
        assert!(
            ok.iter().any(|p| row[4].starts_with(p)),
            "{} is `units only` and its e2e cell `{}` starts with none of {ok:?}",
            row[0],
            row[4]
        );
    }
}
