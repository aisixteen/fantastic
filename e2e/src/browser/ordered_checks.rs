//! The named checks of a canvas probe, kept in the order they were made, and the tail every
//! one of them ends with: the summary, the info print and the `N/M pass` verdict note
//! (the `r` / `info` / `rig.finish(...)` tail, #779 wave 5b).

use super::rig::Rig;
use crate::verdict::Outcome;
use serde_json::{json, Map, Value};

/// The checks of one run: name to verdict, in the order first set; a name set twice keeps
/// its place and its last value (a dict's assignment).
#[derive(Default)]
pub struct Checks(Vec<(String, bool)>);

impl Checks {
    /// An empty set.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Record `name`, and print it as it is made: a test that is working is a test that
    /// is writing (the launcher stops a test whose log goes quiet).
    pub fn set(&mut self, name: &str, ok: bool) {
        println!("  {} {name}", if ok { "ok " } else { "BAD" });
        match self.0.iter_mut().find(|(n, _)| n == name) {
            Some(slot) => slot.1 = ok,
            None => self.0.push((name.to_string(), ok)),
        }
    }

    /// The names that failed, in order.
    #[must_use]
    pub fn failed(&self) -> Vec<&str> {
        self.0
            .iter()
            .filter(|(_, ok)| !*ok)
            .map(|(n, _)| n.as_str())
            .collect()
    }

    /// Every check passed.
    #[must_use]
    pub fn all(&self) -> bool {
        self.0.iter().all(|(_, ok)| *ok)
    }

    /// `all checks pass`, or `failed: a, b`.
    #[must_use]
    pub fn note_all(&self) -> String {
        if self.all() {
            "all checks pass".to_string()
        } else {
            format!("failed: {}", self.failed().join(", "))
        }
    }

    /// `N/M pass`, then ` — failed: a; b`.
    #[must_use]
    pub fn note_count(&self) -> String {
        let failed = self.failed();
        let base = format!("{}/{} pass", self.0.len() - failed.len(), self.0.len());
        if failed.is_empty() {
            base
        } else {
            format!("{base} — failed: {}", failed.join("; "))
        }
    }

    /// The summary object of the checks.
    #[must_use]
    pub fn to_value(&self) -> Value {
        Value::Object(self.0.iter().map(|(k, v)| (k.clone(), json!(v))).collect())
    }

    /// Write the checks and `info` to the rig's summary, and print `info` (its first
    /// `limit` characters; none when `limit` is 0).
    pub fn record(&self, rig: &mut Rig, info: Map<String, Value>, limit: usize) {
        rig.summary.insert("checks".into(), self.to_value());
        let shown: String = serde_json::to_string_pretty(&info)
            .unwrap_or_default()
            .chars()
            .take(limit)
            .collect();
        rig.summary.insert("info".into(), Value::Object(info));
        if limit > 0 {
            println!("{shown}");
        }
    }

    /// [`Checks::record`], then finish with the `N/M pass` verdict.
    pub fn finish(self, rig: &mut Rig, info: Map<String, Value>, limit: usize) -> Outcome {
        self.record(rig, info, limit);
        rig.finish(self.all(), &self.note_count())
    }
}

/// The page's console lines but the WebGL ones, the first 8.
#[must_use]
pub fn page_errors(logs: &[String]) -> Vec<String> {
    logs.iter()
        .filter(|x| !x.contains("WebGL"))
        .take(8)
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_note_counts_and_names_the_failures() {
        let mut c = Checks::new();
        c.set("1 a", true);
        c.set("2 b", false);
        c.set("3 c", false);
        assert_eq!(c.note_count(), "1/3 pass — failed: 2 b; 3 c");
        c.set("2 b", true);
        c.set("3 c", true);
        assert_eq!(c.note_count(), "3/3 pass");
    }

    #[test]
    fn the_short_note_lists_what_failed() {
        let mut c = Checks::new();
        c.set("b", true);
        c.set("a", false);
        c.set("c", false);
        assert_eq!(c.note_all(), "failed: a, c");
        c.set("a", true);
        c.set("c", true);
        assert_eq!(c.note_all(), "all checks pass");
        assert!(c.all());
    }

    #[test]
    fn console_errors_leave_out_webgl() {
        let logs = ["x".to_string(), "WebGL: y".to_string()];
        assert_eq!(page_errors(&logs), ["x"]);
    }

    #[test]
    fn a_name_set_twice_keeps_its_place() {
        let mut c = Checks::new();
        c.set("x", false);
        c.set("y", true);
        c.set("x", true);
        assert_eq!(c.to_value().as_object().unwrap().len(), 2);
        assert!(c.failed().is_empty());
    }
}
