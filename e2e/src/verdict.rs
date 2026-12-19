//! ONE verdict line, so a launcher parses a token instead of guessing.
//!
//! A probe ends with an [`Outcome`]; the probe process prints it as
//! `E2E-VERDICT: PASS|FAIL — note` (or `E2E-SKIP: reason`), byte for byte the line
//! the harness has always printed, so every reader of a run (the launcher, the rig's
//! tail scripts) parses one form. A probe that ends in an error prints neither and
//! is reported `no verdict` — never guessed into a pass or a fail. A probe cannot
//! forget its verdict: its function returns one.

/// The machine marker.
pub const MARKER: &str = "E2E-VERDICT:";
/// The skip marker: a boundary declared up front, counted with the skips.
pub const SKIP: &str = "E2E-SKIP:";

/// How a probe ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// It held; the note says what was measured.
    Pass(String),
    /// It did not; the note names the first failure.
    Fail(String),
    /// It could not be played here, by name.
    Skip(String),
}

impl Outcome {
    /// `Pass(note)` when `ok`, else `Fail(note)`.
    #[must_use]
    pub fn of(ok: bool, note: impl Into<String>) -> Self {
        if ok {
            Self::Pass(note.into())
        } else {
            Self::Fail(note.into())
        }
    }

    /// Two passes of one probe (the spatial canvas, then the page's default fit): a pass only when both are.
    #[must_use]
    pub fn with_fit(self, fit: Self) -> Self {
        let note = |o: &Self| match o {
            Self::Pass(n) | Self::Fail(n) | Self::Skip(n) => n.clone(),
        };
        let ok = matches!(self, Self::Pass(_)) && matches!(fit, Self::Pass(_));
        Self::of(
            ok,
            format!("spatial: {} · fit: {}", note(&self), note(&fit)),
        )
    }

    /// The line the probe process prints (with the blank line before a verdict).
    #[must_use]
    pub fn line(&self) -> String {
        match self {
            Self::Pass(n) => verdict_line(true, n),
            Self::Fail(n) => verdict_line(false, n),
            Self::Skip(r) => format!("{SKIP} {r}"),
        }
    }

    /// The probe process's exit code.
    #[must_use]
    pub fn code(&self) -> i32 {
        i32::from(matches!(self, Self::Fail(_)))
    }
}

/// `\nE2E-VERDICT: PASS — note` (the note and its dash only when there is one).
#[must_use]
pub fn verdict_line(ok: bool, note: &str) -> String {
    let word = if ok { "PASS" } else { "FAIL" };
    if note.is_empty() {
        format!("\n{MARKER} {word}")
    } else {
        format!("\n{MARKER} {word} — {note}")
    }
}

/// A probe's running tally: every check printed as it is made (`  ok  …` /
/// `  BAD …` / `  bug …`), the failures kept for the verdict.
#[derive(Debug, Default)]
pub struct Checks {
    bad: Vec<String>,
    /// The issues of the known bugs that still stand, in check order.
    bugs: Vec<u32>,
}

impl Checks {
    /// An empty tally.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Record one check.
    pub fn need(&mut self, cond: bool, what: impl Into<String>) -> bool {
        let what = what.into();
        println!("  {} {what}", if cond { "ok " } else { "BAD" });
        if !cond {
            self.bad.push(what);
        }
        cond
    }

    /// A KNOWN BUG, kept as an expected failure (#928). `fixed` is the check the fixed code
    /// passes. While it does not, the line reads `  bug #<issue> …`, nothing fails and the
    /// verdict's note names the issue. Once it does, the check FAILS as
    /// `known bug #<issue> is fixed: …`, so the fix is seen and the check becomes a plain
    /// [`Checks::need`]. Returns `fixed`.
    pub fn known_bug(&mut self, issue: u32, fixed: bool, what: impl Into<String>) -> bool {
        let what = what.into();
        if fixed {
            let why = format!("known bug #{issue} is fixed (make it a plain check): {what}");
            println!("  BAD {why}");
            self.bad.push(why);
        } else {
            println!("  bug #{issue} {what}");
            if !self.bugs.contains(&issue) {
                self.bugs.push(issue);
            }
        }
        fixed
    }

    /// A failure that is not a check (a setup step), kept for the verdict.
    pub fn fail(&mut self, what: impl Into<String>) {
        self.bad.push(what.into());
    }

    /// Every failure so far.
    #[must_use]
    pub fn failures(&self) -> &[String] {
        &self.bad
    }

    /// The verdict: `<prefix>: N failed[ — first: …][ · known bugs: #a, #b]`.
    #[must_use]
    pub fn outcome(&self, prefix: &str) -> Outcome {
        let mut note = format!("{prefix}: {} failed", self.bad.len());
        if let Some(first) = self.bad.first() {
            note.push_str(" — first: ");
            note.push_str(first);
        }
        if !self.bugs.is_empty() {
            let bugs: Vec<String> = self.bugs.iter().map(|i| format!("#{i}")).collect();
            note.push_str(" · known bugs: ");
            note.push_str(&bugs.join(", "));
        }
        Outcome::of(self.bad.is_empty(), note)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_line_is_exact() {
        assert_eq!(verdict_line(true, ""), "\nE2E-VERDICT: PASS");
        assert_eq!(
            verdict_line(false, "rust: 1 failed"),
            "\nE2E-VERDICT: FAIL — rust: 1 failed"
        );
        assert_eq!(Outcome::Skip("why".into()).line(), "E2E-SKIP: why");
    }

    #[test]
    fn checks_name_the_first_failure() {
        let mut c = Checks::new();
        c.need(true, "a");
        c.need(false, "b");
        c.need(false, "c");
        assert_eq!(
            c.outcome("rust"),
            Outcome::Fail("rust: 2 failed — first: b".into())
        );
        assert_eq!(
            Checks::new().outcome("rust"),
            Outcome::Pass("rust: 0 failed".into())
        );
        assert_eq!(c.outcome("rust").code(), 1);
    }

    #[test]
    fn a_known_bug_passes_while_it_stands_and_fails_once_fixed() {
        let mut c = Checks::new();
        c.need(true, "a");
        assert!(!c.known_bug(763, false, "a peer line is refused"));
        assert!(!c.known_bug(763, false, "the far pass never runs"));
        assert_eq!(
            c.outcome("rust"),
            Outcome::Pass("rust: 0 failed · known bugs: #763".into())
        );
        assert!(c.known_bug(842, true, "the page stores its root view"));
        assert_eq!(
            c.outcome("rust"),
            Outcome::Fail(
                "rust: 1 failed — first: known bug #842 is fixed (make it a plain check): the page stores its root view · known bugs: #763"
                    .into()
            )
        );
    }
}
