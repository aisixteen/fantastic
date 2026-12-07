//! The real path of `p`, non-strict — what the `fs` clamp compares against its root: every
//! existing component's symlink is FOLLOWED (a dangling one to where it points),
//! a missing tail is kept literal, and `..` is applied after the follow. A
//! lexical compare would admit an outward symlink the OS then follows at open
//! time. ONE copy: `fantastic-file`'s `fs` clamp resolves through this, and so
//! does the kernel's cold tree walk (the substrate cannot depend on a bundle).
//! [`is_absolute`] is what both
//! refuse before resolving anything.

use std::path::{Path, PathBuf};

use crate::sys;

/// The canonical path, with every
/// symlink it can follow followed and a missing tail normalized. The path
/// grammar is the OS family's (`posixpath` / `ntpath`), so the walk lives in
/// [`crate::sys`].
///
/// # Errors
/// A relative `p` absolutizes against the process cwd, and getting the cwd fails when it is gone — the `OSError` text
/// (`[Errno 2] No such file or directory`).
pub fn realpath(p: &Path) -> Result<PathBuf, String> {
    sys::realpath(p)
}

/// The path as the wire spells it, `/` between its
/// parts on every OS. A unix path is itself (a `\` there is a name's own
/// character); a Windows one has its `\` separators turned to `/`.
#[must_use]
pub fn as_posix(p: &Path) -> String {
    sys::as_posix(p)
}

/// Is a request path ABSOLUTE — refused, never re-rooted under a root? A
/// `/`-prefixed path on every OS (a wire path is `/`-separated); on Windows also
/// one with a drive (`C:`) or UNC (`\\server\share`) prefix ([`crate::sys`]).
#[must_use]
pub fn is_absolute(p: &str) -> bool {
    p.starts_with('/') || sys::has_drive(p)
}
