//! WHAT THE DRIVE LOOP COUNTS AND BOUNDS — the transcript's one rendering, the
//! distinct-call progress measure, and every limit in one place.
//!
//! Over a wire there is no provider to wrap (`ProxyReader` read the stream in
//! process), so the pass text comes from the agent's own durable rows
//! ([`super::transcript::Transcript`]); the bounds that act on a landed pass live here:
//!
//! * DISTINCT-CALL progress: progress is doing something not done before, which
//!   covers reading a file for the first time, not only writing ([`distinct_calls`]).

use serde_json::Value;
use std::collections::HashSet;

/// The transcript's box width.
pub const W: usize = 78;

/// Splits on `\n`, `\r`, `\r\n`, `\v`, `\f`, `\x1c`-`\x1e`, NEL, U+2028 and U+2029; no break is kept.
fn splitlines(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut start, mut chars) = (0usize, s.char_indices().peekable());
    while let Some((i, c)) = chars.next() {
        let brk = matches!(
            c,
            '\n' | '\r'
                | '\x0b'
                | '\x0c'
                | '\x1c'
                | '\x1d'
                | '\x1e'
                | '\u{85}'
                | '\u{2028}'
                | '\u{2029}'
        );
        if !brk {
            continue;
        }
        out.push(&s[start..i]);
        let mut next = i + c.len_utf8();
        if c == '\r' && chars.peek().is_some_and(|(_, n)| *n == '\n') {
            chars.next();
            next += 1;
        }
        start = next;
    }
    if start < s.len() {
        out.push(&s[start..]);
    }
    out
}

/// The text of [`boxed`], so it can be tested and printed apart.
#[must_use]
pub fn box_text(title: &str, body: &str, mark: &str) -> String {
    let mut out = format!("\n{title}\n");
    let lines = splitlines(body);
    let lines = if lines.is_empty() { vec![""] } else { lines };
    for raw in lines {
        // an empty line prints nothing: `range(0, 0, W)` has no step
        let chars: Vec<char> = raw.chars().collect();
        for chunk in chars.chunks(W) {
            out.push_str(&format!("  {mark} {}\n", chunk.iter().collect::<String>()));
        }
    }
    out
}

/// Print the transcript's one rendering: hard-wrapped so a 200k-char pass stays
/// readable in a log file rather than becoming one line.
pub fn boxed(title: &str, body: &str, mark: &str) {
    print!("{}", box_text(title, body, mark));
}

/// A JSON value the way a log line prints it: `'text'`, `None`,
/// `True`, numbers as they are, a list as `[…]`, a map as `{'k': v}`.
#[must_use]
pub fn quote_str(v: &Value) -> String {
    match v {
        Value::String(s) => {
            // `repr(str)`: single quotes unless the text holds a `'` and no `"`; the quote,
            // the backslash and the control characters escaped; printable text as it is
            let q = if s.contains('\'') && !s.contains('"') {
                '"'
            } else {
                '\''
            };
            let mut out = String::from(q);
            for c in s.chars() {
                match c {
                    '\\' => out.push_str("\\\\"),
                    '\n' => out.push_str("\\n"),
                    '\r' => out.push_str("\\r"),
                    '\t' => out.push_str("\\t"),
                    c if c == q => {
                        out.push('\\');
                        out.push(c);
                    }
                    c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                        out.push_str(&format!("\\x{:02x}", c as u32))
                    }
                    c => out.push(c),
                }
            }
            out.push(q);
            out
        }
        Value::Null => "None".into(),
        Value::Bool(b) => if *b { "True" } else { "False" }.into(),
        Value::Array(a) => format!(
            "[{}]",
            a.iter().map(quote_str).collect::<Vec<_>>().join(", ")
        ),
        Value::Object(m) => format!(
            "{{{}}}",
            m.iter()
                .map(|(k, x)| format!("{}: {}", quote_str(&Value::String(k.clone())), quote_str(x)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Value::Number(n) => n.to_string(),
    }
}

/// How many DISTINCT calls the model has emitted. Repetition never moves this number;
/// novel work always does — which lets a cap end a re-verify-forever loop without
/// truncating slow work.
#[must_use]
pub fn distinct_calls(transcript: &[String]) -> usize {
    // each message is read on its own: an open fence in one must not hide the next one's calls
    let seen: HashSet<String> = transcript
        .iter()
        .flat_map(|m| super::grammar::scan(m))
        .filter(|f| f.closed)
        .filter_map(|f| f.json.ok())
        .map(|v| v.to_string())
        .collect();
    seen.len()
}

/// Every bound in one place, all overridable from the environment.
#[derive(Debug, Clone, PartialEq)]
pub struct Limits {
    /// Seconds with no new pass before a chain's end is looked for.
    pub idle: f64,
    /// Passes before the run is cut (0 = unbounded).
    pub max_passes: u64,
    /// Passes since the last NEW distinct call before the run is cut (0 = unbounded).
    pub no_progress: u64,
    /// The model's REAL window.
    pub ctx: u64,
    /// `SHOW_SYSTEM=1`.
    pub show_system: bool,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            idle: 25.0,
            max_passes: 40,
            no_progress: 32,
            ctx: 262_144,
            show_system: false,
        }
    }
}

impl Limits {
    /// The limits from `env` (`IDLE`, `MAX_PASSES`, `NO_PROGRESS`, `CTX`,
    /// `SHOW_SYSTEM`), the defaults where a variable is unset.
    ///
    /// # Errors
    /// A variable that is set and is not a number.
    pub fn from_env_with(env: impl Fn(&str) -> Option<String>) -> crate::Result<Self> {
        let d = Self::default();
        fn num<T: std::str::FromStr>(
            env: &impl Fn(&str) -> Option<String>,
            k: &str,
            cur: T,
        ) -> crate::Result<T> {
            match env(k) {
                None => Ok(cur),
                Some(v) => v
                    .trim()
                    .parse::<T>()
                    .map_err(|_| format!("{k}={v:?} is not a number").into()),
            }
        }
        Ok(Self {
            idle: num(&env, "IDLE", d.idle)?,
            max_passes: num(&env, "MAX_PASSES", d.max_passes)?,
            no_progress: num(&env, "NO_PROGRESS", d.no_progress)?,
            ctx: num(&env, "CTX", d.ctx)?,
            show_system: env("SHOW_SYSTEM").as_deref() == Some("1"),
        })
    }

    /// [`Limits::from_env_with`] over this process's environment.
    ///
    /// # Errors
    /// As [`Limits::from_env_with`].
    pub fn from_env() -> crate::Result<Self> {
        Self::from_env_with(|k| std::env::var(k).ok())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_box_wraps_and_marks_every_line() {
        let body = format!("{}\nshort\n\nlast", "x".repeat(80));
        let t = box_text("── pass 1 · ASSISTANT ←", &body, "▌");
        let lines: Vec<&str> = t.lines().collect();
        assert_eq!(lines[0], "");
        assert_eq!(lines[1], "── pass 1 · ASSISTANT ←");
        assert_eq!(lines[2], format!("  ▌ {}", "x".repeat(78)));
        assert_eq!(lines[3], "  ▌ xx");
        assert_eq!(lines[4], "  ▌ short");
        assert_eq!(lines[5], "  ▌ last", "an empty line prints nothing");
        assert_eq!(box_text("t", "", "│"), "\nt\n");
        assert_eq!(splitlines("a\r\nb\rc\n"), ["a", "b", "c"]);
    }

    #[test]
    fn values_print_as_quoted_reprs() {
        use serde_json::json;
        assert_eq!(quote_str(&json!("a")), "'a'");
        assert_eq!(quote_str(&json!("it's")), "\"it's\"");
        assert_eq!(quote_str(&json!("a\nb\\")), "'a\\nb\\\\'");
        assert_eq!(
            quote_str(&json!("open('x', \"y\")")),
            "'open(\\'x\\', \"y\")'"
        );
        assert_eq!(quote_str(&json!("\u{1}é")), "'\\x01é'");
        assert_eq!(quote_str(&json!(null)), "None");
        assert_eq!(
            quote_str(&json!([true, 1, "x", null])),
            "[True, 1, 'x', None]"
        );
        assert_eq!(quote_str(&json!({"a": [1.5]})), "{'a': [1.5]}");
    }

    #[test]
    fn repetition_never_moves_distinct_calls() {
        let one = r#"{"name":"send","arguments":{"routing":{"target_id":"a"}}}"#;
        let spaced =
            "\n  {\"name\": \"send\", \"arguments\": {\"routing\": {\"target_id\": \"a\"}}}\n";
        let two = r#"{"name":"send","arguments":{"routing":{"target_id":"b"}}}"#;
        assert_eq!(distinct_calls(&[one.into(), one.into()]), 1);
        assert_eq!(
            distinct_calls(&[one.into(), spaced.into()]),
            1,
            "the same JSON is the same call, however it is spaced"
        );
        assert_eq!(distinct_calls(&[one.into(), two.into()]), 2);
        assert_eq!(distinct_calls(&[]), 0);
    }

    #[test]
    fn limits_come_from_the_env_and_name_a_bad_value() {
        let env = |k: &str| match k {
            "IDLE" => Some("90".to_string()),
            "MAX_PASSES" => Some("12".to_string()),
            "SHOW_SYSTEM" => Some("1".to_string()),
            _ => None,
        };
        let l = Limits::from_env_with(env).unwrap();
        assert_eq!(
            (l.idle, l.max_passes, l.no_progress, l.ctx, l.show_system),
            (90.0, 12, 32, 262_144, true)
        );
        let bad = Limits::from_env_with(|k| (k == "NO_PROGRESS").then(|| "x".to_string()))
            .unwrap_err()
            .to_string();
        assert!(bad.contains("NO_PROGRESS"), "{bad}");
    }
}
