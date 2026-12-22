//! user_home_store — THE USER'S HOME: one agent, `home` (`user_store.tools`,
//! [`user_store`]), keeps the keys' refs ([`secrets`]) and the stored fantastic
//! locations, in the user's home dir:
//!
//! ```text
//!   <home>/                        0700   FANTASTIC_HOME, else ~/.fantastic
//!   ├── user/                      0700   what the user keeps (owner 2026-10-19)
//!   │   └── keys/                  0700   the key mode + refs (`secrets`)
//!   └── fantastics/                0700   the stored locations (`user_store`)
//! ```
//!
//! THE BINARY OWNS IT. Its directory is fixed when the CLI registers it
//! ([`user_store::UserStore::new`]); nothing on a record can move it. A project record
//! naming this module — a cloned tree, an AI's `create_agent` — gets the same
//! store, so it cannot read another location. WHO reaches it is the callers'
//! own `can` lines, as for every agent.
//!
//! Files `0600`, dirs `0700`, created with that mode (no window); a file or dir
//! readable by others is refused, naming the `chmod`. Writes are atomic (temp +
//! rename).

#![deny(missing_docs)]

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use fantastic_kernel::refusal::{refusal, refusal_hint, BAD_ARG, UNAUTHORIZED};
use serde_json::Value;

/// The environment variable that names the home dir; unset → `~/.fantastic`.
pub const HOME_VAR: &str = "FANTASTIC_HOME";

/// The user's group under the home: `user`.
pub fn user_dir(home: &Path) -> PathBuf {
    home.join("user")
}

/// Create `dir` and every missing level up from `home`, each `0700`; refuse any
/// level others can read.
pub(crate) fn private_dirs(home: &Path, dir: &Path) -> Result<(), Value> {
    let mut levels = vec![home.to_path_buf()];
    if let Ok(rest) = dir.strip_prefix(home) {
        let mut at = home.to_path_buf();
        for c in rest.components() {
            at.push(c);
            levels.push(at.clone());
        }
    }
    for d in &levels {
        if !d.exists() {
            sys::create_private_dir(d)
                .map_err(|e| refusal(BAD_ARG, format!("user_home_store: {}: {e}", d.display())))?;
        }
        private(d, true)?;
    }
    Ok(())
}

/// Where the user's home is, resolved ONCE by the binary: `FANTASTIC_HOME`, else
/// `$HOME/.fantastic` (`%USERPROFILE%\.fantastic` on Windows). `Err` names what is
/// missing — never guessed.
pub fn home_dir_from_env() -> Result<PathBuf, String> {
    if let Some(h) = std::env::var_os(HOME_VAR).filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(h));
    }
    match std::env::var_os(sys::USER_HOME).filter(|v| !v.is_empty()) {
        Some(h) => Ok(PathBuf::from(h).join(".fantastic")),
        None => Err(crate::REFUSALS.render(
            "no_home",
            &[
                ("home_var", HOME_VAR),
                ("user_home", &sys::USER_HOME.to_string()),
            ],
        )),
    }
}

/// Refuse a path others can read or write — the ssh rule — naming the fix.
pub(crate) fn private(p: &Path, dir: bool) -> Result<(), Value> {
    let mode = sys::mode_of(p)
        .map_err(|e| refusal(BAD_ARG, format!("user_home_store: {}: {e}", p.display())))?;
    if mode & 0o077 != 0 {
        return Err(refusal_hint(
            UNAUTHORIZED,
            crate::REFUSALS.render(
                "readable_by_others",
                &[
                    ("path", &p.display().to_string()),
                    ("mode", &format!("{mode:o}")),
                ],
            ),
            sys::private_fix(p, dir),
        ));
    }
    Ok(())
}

/// Write `bytes` to `path` atomically, created `0600`.
pub(crate) fn write_private(path: &Path, bytes: &[u8]) -> Result<(), Value> {
    // a fresh name per write, gone when the write fails: a leftover never blocks the next one
    let tmp = path.with_extension(format!(
        "{STAGED}{}",
        fantastic_kernel::lifecycle::token_hex(4)
    ));
    let io =
        |e: std::io::Error| refusal(BAD_ARG, format!("user_home_store: {}: {e}", path.display()));
    let mut f = sys::create_private_file(&tmp).map_err(io)?;
    let written = f.write_all(bytes).and_then(|()| f.sync_all());
    drop(f);
    written.and_then(|()| fs::rename(&tmp, path)).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        io(e)
    })
}

/// How the extension of [`write_private`]'s staging file starts.
const STAGED: &str = "tmp.";

/// Is `name` a staging file [`write_private`] made for `file`?
pub(crate) fn is_staged(name: &str, file: &str) -> bool {
    Path::new(file)
        .with_extension(STAGED)
        .to_str()
        .is_some_and(|start| name.starts_with(start))
}

pub(crate) fn read_private(path: &Path) -> Result<Option<Vec<u8>>, Value> {
    if !path.exists() {
        return Ok(None);
    }
    private(path, false)?;
    fs::read(path)
        .map(Some)
        .map_err(|e| refusal(BAD_ARG, format!("user_home_store: {}: {e}", path.display())))
}

pub mod secrets;
mod sys;
pub mod user_store;

#[cfg(test)]
mod tests;

/// The descriptions of this crate's verb and record schemas, by key (#760).
pub(crate) static SCHEMA_TEXTS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/schema.txt"));

/// This crate's refusal and error texts, by key (#760).
pub(crate) static REFUSALS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/refusals.txt"));
