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
    assert!(
        lines.contains(&HEADER),
        "the closed-issues table lacks the header `{HEADER}`"
    );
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

/// The floors of the scans below, each under today's count (336 rows, 2 gap lines, 645 cited unit
/// tests, 177 cited e2e folders on 2026-12-14): a table that reads as empty fails at the floor
/// instead of passing every row check (#928).
const MIN_ROWS: usize = 300;
const MIN_GAPS: usize = 1;
const MIN_UNIT_CITES: usize = 500;
const MIN_FOLDER_CITES: usize = 150;

/// The issue rows of `text`; a table with no header reads as none, where `rows` refuses.
fn rows_of(text: &str) -> usize {
    if section(text, "Closed issues").contains(&HEADER) {
        rows(text).len()
    } else {
        0
    }
}

/// What is wrong with the status of each row of `text`, and with each `owner-accepted` row's gap line.
fn status_problems(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let gaps = section(text, "Gap list");
    for row in &rows(text) {
        if row.len() != 6 {
            out.push(format!("a row must have six cells: {row:?}"));
            continue;
        }
        let status = row[5].as_str();
        if !STATUSES.contains(&status) {
            out.push(format!(
                "{}: status `{status}` is not one of {STATUSES:?}",
                row[0]
            ));
        } else if status == "missing" {
            out.push(format!(
                "{} is a closed issue whose row says `missing`: write its test, or the owner accepts the gap (`owner-accepted`, with a gap line)",
                row[0]
            ));
        } else if status == "owner-accepted"
            && !gaps
                .iter()
                .any(|l| l.starts_with(&format!("| {} |", row[0])))
        {
            out.push(format!(
                "{} is `owner-accepted` but the gap list has no row giving the reason",
                row[0]
            ));
        }
    }
    out
}

/// The gap lines of `text` whose issue has no `owner-accepted` row.
fn orphan_gaps(text: &str) -> Vec<String> {
    let all = rows(text);
    section(text, "Gap list")
        .into_iter()
        .filter(|l| l.starts_with("| #"))
        .map(|l| {
            l.trim_start_matches("| ")
                .split(' ')
                .next()
                .unwrap_or("")
                .to_string()
        })
        .filter(|issue| {
            !all.iter()
                .any(|r| r[0] == *issue && r[5] == "owner-accepted")
        })
        .collect()
}

/// Whether the test fn `name` of the source `body` carries `#[ignore]`: a normal run skips it.
fn is_ignored(body: &str, name: &str) -> bool {
    let decl = format!("fn {name}(");
    let above: Vec<&str> = body.lines().take_while(|l| !l.contains(&decl)).collect();
    above.len() < body.lines().count()
        && above
            .iter()
            .rev()
            .map(|l| l.trim_start())
            .take_while(|l| l.starts_with("#[") || l.starts_with("//"))
            .any(|l| l.starts_with("#[ignore"))
}

/// `(cites read, problems)` of the unit tests the table names: each `name` must be in its `file`
/// and run in a normal run.
fn unit_cites(text: &str, root: &std::path::Path) -> (usize, Vec<String>) {
    let mut seen = 0;
    let mut bad = Vec::new();
    for row in rows(text) {
        for entry in row[3].split("<br>") {
            // An entry is "`name` in `path`"; "+N more" and "n/a" entries name nothing.
            let spans = code_spans(entry);
            let [name, file] = spans[..] else { continue };
            seen += 1;
            match fs::read_to_string(root.join(file)) {
                Err(_) => bad.push(format!(
                    "{} cites `{name}`, but {file} does not exist",
                    row[0]
                )),
                Ok(body) if !body.contains(name) => {
                    bad.push(format!("{} cites `{name}`, which is not in {file}", row[0]))
                }
                Ok(body) if is_ignored(&body, name) => bad.push(format!(
                    "{} cites `{name}`, which is ignored in {file}: it proves nothing",
                    row[0]
                )),
                Ok(_) => {}
            }
        }
    }
    (seen, bad)
}

/// `(cites read, problems)` of the e2e folders the table names.
fn folder_cites(text: &str, root: &std::path::Path) -> (usize, Vec<String>) {
    let mut seen = 0;
    let mut bad = Vec::new();
    for row in rows(text) {
        for span in code_spans(&row[4]) {
            seen += 1;
            if !root.join(span).is_dir() {
                bad.push(format!(
                    "{} cites `{span}`, which is not a folder in the repo",
                    row[0]
                ));
            }
        }
    }
    (seen, bad)
}

/// The `units only` rows of `text` whose e2e cell says nothing of why.
fn unexplained_units_only(text: &str) -> Vec<String> {
    let ok = ["deferred to the e2e phase", "n/a (", "bulk change touched"];
    rows(text)
        .iter()
        .filter(|r| r[5] == "units only" && !ok.iter().any(|p| r[4].starts_with(p)))
        .map(|r| {
            format!(
                "{} is `units only` and its e2e cell `{}` starts with none of {ok:?}",
                r[0], r[4]
            )
        })
        .collect()
}

/// Each count of `counts` (`(what, count, floor)`) under its floor, as a sentence.
fn below_floor(counts: &[(&str, usize, usize)]) -> Vec<String> {
    counts.iter().filter(|(_, n, min)| n < min).map(|(what, n, min)| format!("the table has {n} {what}, fewer than {min}: a scan that reads nothing proves nothing")).collect()
}

/// THE EMPTY-SCAN CONTROL of the four floors (#928): an empty table fails each by name, one at
/// each floor passes.
#[test]
fn an_empty_table_fails_every_floor() {
    let empty = "## Closed issues\n\n## Gap list\n";
    let counts = |t: &str| -> Vec<(&'static str, usize, usize)> {
        let gaps = section(t, "Gap list")
            .into_iter()
            .filter(|l| l.starts_with("| #"))
            .count();
        let (units, folders) = if rows_of(t) == 0 {
            (0, 0)
        } else {
            (unit_cites(t, &root()).0, folder_cites(t, &root()).0)
        };
        vec![
            ("issue rows", rows_of(t), MIN_ROWS),
            ("gap lines", gaps, MIN_GAPS),
            ("cited unit tests", units, MIN_UNIT_CITES),
            ("cited e2e folders", folders, MIN_FOLDER_CITES),
        ]
    };
    assert_eq!(below_floor(&counts(empty)).len(), 4);
    assert_eq!(below_floor(&counts(&doc())), Vec::<String>::new());
    assert_eq!(
        below_floor(&[
            ("issue rows", MIN_ROWS, MIN_ROWS),
            ("gap lines", MIN_GAPS - 1, MIN_GAPS)
        ])
        .len(),
        1
    );
}

#[test]
fn every_row_has_a_known_status_none_is_missing_and_an_accepted_row_has_a_gap_line() {
    let text = doc();
    let bad = below_floor(&[("issue rows", rows_of(&text), MIN_ROWS)]);
    assert!(bad.is_empty(), "{bad:?}");
    let bad = status_problems(&text);
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn every_gap_line_belongs_to_an_owner_accepted_row() {
    let text = doc();
    let gaps = section(&text, "Gap list")
        .into_iter()
        .filter(|l| l.starts_with("| #"))
        .count();
    let bad = below_floor(&[("gap lines", gaps, MIN_GAPS)]);
    assert!(bad.is_empty(), "{bad:?}");
    assert_eq!(
        orphan_gaps(&text),
        Vec::<String>::new(),
        "gap lines whose row is not `owner-accepted`"
    );
}

#[test]
fn named_unit_tests_exist() {
    let (seen, bad) = unit_cites(&doc(), &root());
    let low = below_floor(&[("cited unit tests", seen, MIN_UNIT_CITES)]);
    assert!(low.is_empty(), "{low:?}");
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

#[test]
fn named_e2e_folders_exist() {
    let (seen, bad) = folder_cites(&doc(), &root());
    let low = below_floor(&[("cited e2e folders", seen, MIN_FOLDER_CITES)]);
    assert!(low.is_empty(), "{low:?}");
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// A `units only` row says why no e2e is named: one is owed (user-visible behaviour),
/// the behaviour is a kernel or library one, or the change was too wide for one folder.
#[test]
fn a_units_only_row_says_why_it_has_no_e2e() {
    let bad = unexplained_units_only(&doc());
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// The real table with `extra` rows added to the closed-issues table and `gap` lines to the gap
/// list, the last section.
fn planted(extra: &[&str], gap: &[&str]) -> String {
    let text = doc();
    assert!(
        text.rfind("\n## Gap list")
            .is_some_and(|g| !text[g + 1..].contains("\n## ")),
        "the gap list is the last section"
    );
    let next = "\n## Reopened by the coverage check";
    assert!(
        text.contains(next),
        "the section after the closed-issues table"
    );
    let text = text.replacen(next, &format!("\n{}\n{next}", extra.join("\n")), 1);
    format!("{text}\n{}\n", gap.join("\n"))
}

/// THE NEGATIVE CONTROLS of the four scans above (#928): the real table plus planted rows and gap
/// lines, each fails its scan and the failure names the plant; the real table passes first.
#[test]
fn planted_rows_fail_each_scan_by_name() {
    let real = doc();
    assert!(
        status_problems(&real).is_empty()
            && orphan_gaps(&real).is_empty()
            && unexplained_units_only(&real).is_empty()
    );
    let root = root();
    assert!(unit_cites(&real, &root).1.is_empty() && folder_cites(&real, &root).1.is_empty());

    let rows = [
        "| #9001 | b | pr | `Closed issues` in `docs/coverage.md` | n/a (x) | missing |",
        "| #9002 | b | pr | `Closed issues` in `docs/coverage.md` | n/a (x) | fancy |",
        "| #9003 | b | pr | `Closed issues` in `docs/coverage.md` | n/a (x) | owner-accepted |",
        "| #9004 | b | pr | `no_such_test_anywhere_x` in `docs/coverage.md` | `e2e/tests/planted/E0_nothing` | units only |",
        "| #9005 | b | pr | `Closed issues` in `docs/no_such_file.md` | n/a (x) | covered |",
        "| #9007 | b | pr | `a_create_on_a_peer_is_gated_on_the_peer_target` in `src/lib/rust/crates/fantastic-kernel/tests/peer_addressing.rs` | n/a (x) | covered |",
    ];
    let text = planted(&rows, &["| #9006 | orphan |"]);
    let got = status_problems(&text);
    assert_eq!(got.len(), 3, "{got:?}");
    assert!(
        got[0].starts_with("#9001 is a closed issue whose row says `missing`"),
        "{got:?}"
    );
    assert!(got[1].starts_with("#9002: status `fancy`"), "{got:?}");
    assert_eq!(
        got[2],
        "#9003 is `owner-accepted` but the gap list has no row giving the reason"
    );
    assert_eq!(orphan_gaps(&text), ["#9006"]);
    assert_eq!(unexplained_units_only(&text).len(), 1);
    assert!(unexplained_units_only(&text)[0].starts_with("#9004 is `units only`"));
    let (_, units) = unit_cites(&text, &root);
    assert_eq!(
        units,
        [
            "#9004 cites `no_such_test_anywhere_x`, which is not in docs/coverage.md".to_string(),
            "#9005 cites `Closed issues`, but docs/no_such_file.md does not exist".to_string(),
            "#9007 cites `a_create_on_a_peer_is_gated_on_the_peer_target`, which is ignored in src/lib/rust/crates/fantastic-kernel/tests/peer_addressing.rs: it proves nothing".to_string()
        ]
    );
    let (_, folders) = folder_cites(&text, &root);
    assert_eq!(
        folders,
        ["#9004 cites `e2e/tests/planted/E0_nothing`, which is not a folder in the repo"]
    );
}
