//! The shell quoting a probe's exec allowlist uses, and the allowlist line that names an
//! interpreter (found by [`crate::pyexec::python`]).

/// `s` quoted for a shell: left bare when it is only safe characters, else single-quoted.
#[must_use]
pub fn shlex_quote(s: &str) -> String {
    if !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "@%+=:,./-_".contains(c))
    {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\"'\"'"))
    }
}

/// The exec allowlist entry for `python -c <program>`: it matches the shell-joined
/// line, the interpreter quoted by [`shlex_quote`].
#[must_use]
pub fn allowed_dash_c(py: &str) -> String {
    format!("{} -c .*", regex::escape(&shlex_quote(py)))
}
