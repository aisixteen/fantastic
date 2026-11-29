//! The interpreter an `exec_bridge` probe runs (`python3` on the rig, found on PATH as
//! the Python probes took `sys.executable`), and the allowlist line that names it.

use crate::Result;

/// `s` quoted for a shell the way `shlex.quote` does.
#[must_use]
pub fn shlex_quote(s: &str) -> String {
    if !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "@%+=:,./-_".contains(c)) {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\"'\"'"))
    }
}

/// The absolute path of `python3` on PATH.
///
/// # Errors
/// No `python3` on PATH.
pub fn python() -> Result<String> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    for d in std::env::split_paths(&path) {
        let p = d.join("python3");
        if p.is_file() {
            return Ok(p.display().to_string());
        }
    }
    Err("no python3 on PATH".into())
}

/// The exec allowlist entry for `python -c <program>`: it matches the shell-joined
/// line, the interpreter quoted as `shlex` does.
#[must_use]
pub fn allowed_dash_c(py: &str) -> String {
    format!("{} -c .*", regex::escape(&shlex_quote(py)))
}
