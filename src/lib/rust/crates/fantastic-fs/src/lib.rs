//! fs — THE single clamped disk surface.
//!
//! This module is the ONLY place this runtime opens a path that came from a
//! caller. The running-dir law lives here (a `root` is clamped to the running
//! dir; a `path` is clamped to that root — `../`, absolute paths and outward
//! symlinks all refuse), so the clamp is **unbypassable** for every path a caller
//! names: nothing reads or writes one outside its allowed root by going around
//! this module. The cold bring-up read `static_loader` does before any
//! file_bridge agent exists is not exempt — it calls [`resolve`] here. Nor is `credential_store`'s
//! `file` backend — secrets at an ABSOLUTE path outside the running dir by
//! design, written 0600 ([`write_bytes`]) and read through ONE `O_NOFOLLOW` open
//! judged on its own descriptor ([`read_private`]).
//!
//! The ONLY disk code outside this module (none of it opens a caller-named path):
//! - the substrate crate `fantastic-kernel`, which cannot depend on a bundle:
//!   `bootstrap.rs` (creates `.fantastic`, reads the root record, writes the
//!   virgin seed's root record), `persistence.rs` (`walk_tree` — the cold tree
//!   read, also behind a loader's `disk_parents`; `read_record_at` /
//!   `write_record_at`) and `lock.rs` (`lock.yaml`);
//! - [`fantastic_bundle::realpath`] — the ONE copy of `realpath`,
//!   shared by this module's clamp and the kernel's cold walk (`persistence.rs`
//!   `clamp`): `lstat` + `readlink` per component, and `getcwd` for a relative
//!   path — metadata only, it opens nothing;
//! - the `fantastic-cli` binary's `.env` read (`load_dotenv`);
//! - `fantastic-exec-bridge`'s process plumbing: `spawn::all_pids` lists `/proc`
//!   (Linux) for a job's session members; `spawn::resolve` probes the child's
//!   `PATH` dirs for a bare command (`is_file` + `access` — metadata only; the OS
//!   opens what it execs); `pty::mkdtemp` creates a PTY job's paste scratch dir
//!   in the system temp dir — the image itself is written through here;
//! - `fantastic-file`'s `list`, which stats the entries [`list_dir`] returned —
//!   paths this module already clamped.
//!
//! Resolution is [`fantastic_bundle::realpath`]: every existing
//! component's symlink is FOLLOWED, a missing tail is kept literal, and `..` is
//! applied after the follow. A lexical compare would admit an outward symlink the
//! OS then follows at open time.
//!
//! Every function takes `(root, path)`: `root` is the clamp boundary, `path` is
//! relative to it. Errors are the text of the clamp's refusal or the OS error, so
//! a caller renders `str(e)` by forwarding the string.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use fantastic_bundle::{
    io_error_str, is_absolute, os_error_str2, quote_str, realpath, utf8_decode_error_str,
};

mod sys;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
#[cfg(test)]
mod tests;

/// This crate's refusal texts, by key (#760).
static TEXTS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/refusals.txt"));

/// `work` on one of the runtime's blocking threads, and its answer: what touches the disk
/// (or anything else that may keep its thread) never runs on a thread the agents share, so
/// a disk that does not answer holds up its own caller alone. `work` runs to its end once
/// it began, also when the caller is cut: what must live as long (a lock) moves into it.
/// It has no dispatch identity: read `current_origin` before, and pass it in.
///
/// # Panics
/// With `work`'s own panic.
pub async fn off<T, F>(work: F) -> T
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    match tokio::task::spawn_blocking(work).await {
        Ok(v) => v,
        Err(e) => match e.try_into_panic() {
            Ok(p) => std::panic::resume_unwind(p),
            // the runtime is going down: this task goes with it
            Err(_) => std::future::pending().await,
        },
    }
}

/// Clamp `root` to `base` (the folder the kernel's
/// [`fantastic_kernel::Kernel::record_root`] names: the state folder for `@state`/`@self`,
/// the work folder otherwise). A relative root resolves under `base`; an absolute root is
/// allowed only if it lies inside `base`; `..`/symlink escapes refuse.
///
/// # Errors
/// `fs: root '<raw>' escapes the running dir` — the `ValueError` text; the
/// cwd's `OSError` text when a relative path cannot absolutize ([`realpath`]).
pub fn resolve_root(root: &str, base: &Path) -> Result<PathBuf, String> {
    let base = realpath(base)?;
    let joined = if is_absolute(root) {
        PathBuf::from(root)
    } else {
        base.join(root)
    };
    let resolved = realpath(&joined)?;
    if !resolved.starts_with(&base) {
        return Err(TEXTS.render("root_escapes", &[("root", &quote_str(root))]));
    }
    Ok(resolved)
}

/// Clamp `path` within `root` (itself already the clamped
/// root). The target may not escape via `..`, an absolute path or a symlink,
/// dangling or not.
///
/// # Errors
/// `fs: path '<path>' escapes root` — the `ValueError` text; the cwd's
/// `OSError` text when a relative root cannot absolutize ([`realpath`]).
pub fn resolve(root: &Path, path: &str) -> Result<PathBuf, String> {
    clamp(root, path).map_err(Clamp::into_text)
}

/// Does the clamp refuse `path` ITSELF — absolute, or landing outside `root`
/// through `..` or a symlink — as [`resolve`] would? That is the caller's
/// argument at fault; an OS failure while resolving is not, and answers `false`.
#[must_use]
pub fn escapes(root: &Path, path: &str) -> bool {
    matches!(clamp(root, path), Err(Clamp::Escapes(_)))
}

/// Why [`clamp`] refused: the path escapes the root (the caller's argument), or
/// the OS failed while resolving it.
enum Clamp {
    Escapes(String),
    Os(String),
}

impl Clamp {
    fn into_text(self) -> String {
        match self {
            Self::Escapes(e) | Self::Os(e) => e,
        }
    }
}

/// [`resolve`], its refusal told apart: an escape or an OS failure.
fn clamp(root: &Path, path: &str) -> Result<PathBuf, Clamp> {
    let root_p = realpath(root).map_err(Clamp::Os)?;
    let escapes = |root_p: &Path| {
        Clamp::Escapes(TEXTS.render(
            "path_escapes",
            &[
                ("path", &quote_str(path)),
                ("hint", &not_found_hint(root_p, path)),
            ],
        ))
    };
    if is_absolute(path) {
        // An absolute path is a hard escape — refused, never silently re-rooted
        // (a stripped slash would serve `/etc/passwd` as `root/etc/passwd`).
        return Err(escapes(&root_p));
    }
    let target = if path.is_empty() {
        root_p.clone()
    } else {
        realpath(&root_p.join(path)).map_err(Clamp::Os)?
    };
    if !target.starts_with(&root_p) {
        // the two paths said, LOUD: the error text names neither
        fantastic_kernel::elog!(
            "  [fs] {} resolved to {} — not under {}",
            quote_str(path),
            target.display(),
            root_p.display()
        );
        return Err(escapes(&root_p));
    }
    Ok(target)
}

/// Hint appended to a `not found` refusal: names the root and the relative form
/// of the path (issue #305). An absolute path inside the root shows its relative
/// form; a path that repeats the root's own name shows it stripped.
pub fn not_found_hint(root: &Path, path: &str) -> String {
    let root_s = root.display().to_string();
    if is_absolute(path) {
        if let Ok(rel) = Path::new(path).strip_prefix(root) {
            return TEXTS.render(
                "relative_to_e_g",
                &[("root", &root_s), ("example", &rel.display().to_string())],
            );
        }
        return TEXTS.render("relative_to", &[("root", &root_s)]);
    }
    if let Some(base) = root.file_name().and_then(|n| n.to_str()) {
        if let Some(stripped) = path.strip_prefix(&format!("{base}/")) {
            return TEXTS.render(
                "relative_to_e_g",
                &[("root", &root_s), ("example", stripped)],
            );
        }
    }
    TEXTS.render("relative_to", &[("root", &root_s)])
}

/// The UNRESOLVED leaf under a resolved parent, the
/// path a symlink itself lives at. [`resolve`] follows a link all the way to its
/// target, so the leaf must be probed before the follow.
///
/// # Errors
/// The parent is still clamped, so the leaf cannot escape.
pub fn lexical_leaf(root: &Path, path: &str) -> Result<PathBuf, String> {
    let (parent_rel, name) = match path.rfind('/') {
        Some(i) => (&path[..i], &path[i + 1..]),
        None => ("", path),
    };
    let parent = resolve(root, parent_rel)?;
    Ok(if name.is_empty() {
        parent
    } else {
        parent.join(name)
    })
}

/// True if `path` ITSELF is a symlink (dangling or
/// not); `exists()` follows links, so a dangling one reports absent while still
/// occupying the name.
///
/// # Errors
/// The clamp's text, when the leaf's parent escapes the root.
pub fn is_symlink(root: &Path, path: &str) -> Result<bool, String> {
    Ok(std::fs::symlink_metadata(lexical_leaf(root, path)?)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false))
}

/// Whole-file utf-8 read.
///
/// # Errors
/// The `OSError` text, or its `UnicodeDecodeError` text for non-utf-8 bytes.
pub fn read_text(root: &Path, path: &str) -> Result<String, String> {
    let target = resolve(root, path)?;
    let bytes = std::fs::read(&target).map_err(|e| io_error_str(&e, &target))?;
    String::from_utf8(bytes).map_err(|e| utf8_decode_error_str(e.as_bytes(), &e.utf8_error()))
}

/// The whole file.
///
/// # Errors
/// The `OSError` text.
pub fn read_bytes(root: &Path, path: &str) -> Result<Vec<u8>, String> {
    let target = resolve(root, path)?;
    std::fs::read(&target).map_err(|e| io_error_str(&e, &target))
}

/// The whole file, handed to `each` a piece at a time and never held whole: a reader
/// that keeps only a part of a large file takes it from here. `each` answers whether
/// it wants the next piece.
///
/// # Errors
/// The `OSError` text.
pub fn read_pieces(
    root: &Path,
    path: &str,
    mut each: impl FnMut(&[u8]) -> bool,
) -> Result<(), String> {
    use std::io::Read;
    let target = resolve(root, path)?;
    let mut f = std::fs::File::open(&target).map_err(|e| io_error_str(&e, &target))?;
    let mut buf = vec![0u8; READ_PIECE];
    loop {
        match f.read(&mut buf) {
            Ok(0) => return Ok(()),
            Ok(n) => {
                if !each(&buf[..n]) {
                    return Ok(());
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(io_error_str(&e, &target)),
        }
    }
}

/// The most [`read_pieces`] hands over at once, in bytes.
pub const READ_PIECE: usize = 1024 * 1024;

/// One chunk at `offset`, plus the file's total size.
/// The buffer grows only to what EXISTS (`take(length)`), never an up-front
/// allocation a caller-chosen 1 PB `length` would abort the kernel on.
///
/// # Errors
/// The `OSError` text.
pub fn read_chunk(
    root: &Path,
    path: &str,
    offset: u64,
    length: u64,
) -> Result<(Vec<u8>, u64), String> {
    use std::io::{Read, Seek, SeekFrom};
    let target = resolve(root, path)?;
    let total = std::fs::metadata(&target)
        .map_err(|e| io_error_str(&e, &target))?
        .len();
    let mut f = std::fs::File::open(&target).map_err(|e| io_error_str(&e, &target))?;
    f.seek(SeekFrom::Start(offset))
        .map_err(|e| io_error_str(&e, &target))?;
    let mut buf = Vec::new();
    f.take(length)
        .read_to_end(&mut buf)
        .map_err(|e| io_error_str(&e, &target))?;
    Ok((buf, total))
}

/// Write one chunk at `offset` (`None` ⇒ append at
/// end). `truncate` (or a first write to a new file) starts fresh. Returns
/// `(offset_written, new_size)`.
///
/// # Errors
/// The `OSError` text.
pub fn write_chunk(
    root: &Path,
    path: &str,
    data: &[u8],
    offset: Option<u64>,
    truncate: bool,
) -> Result<(u64, u64), String> {
    use std::io::{Seek, SeekFrom, Write};
    let target = resolve(root, path)?;
    mkdir_parents(&target, false)?;
    let exists = target.exists();
    if truncate || !exists {
        std::fs::write(&target, b"").map_err(|e| io_error_str(&e, &target))?;
    }
    let off = match offset {
        Some(o) => o,
        None => std::fs::metadata(&target)
            .map_err(|e| io_error_str(&e, &target))?
            .len(),
    };
    let mut f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&target)
        .map_err(|e| io_error_str(&e, &target))?;
    f.seek(SeekFrom::Start(off))
        .map_err(|e| io_error_str(&e, &target))?;
    f.write_all(data).map_err(|e| io_error_str(&e, &target))?;
    let size = std::fs::metadata(&target)
        .map_err(|e| io_error_str(&e, &target))?
        .len();
    Ok((off, size))
}

/// Whole-file write, parent dirs created. `atomic`
/// commits through a sibling `.tmp` + rename; a non-atomic write is the
/// in-place one a streaming sink wants.
///
/// `mode` (atomic only) creates the file with exactly those permission bits — a
/// 0600 secret file is never readable by others, not even between create and
/// chmod: the `.tmp` is created `O_EXCL` with the mode, then `fchmod`ed to it
/// (the umask may have narrowed it; never widened). The directories a private file (no
/// group/other bits) needs and does not find are made private too. Without one, a file that is
/// replaced keeps its own bits: a script stays executable, a private file private.
///
/// # Errors
/// The `OSError` text, the clamp's `ValueError` text, or
/// `fs: `mode` needs an atomic write` for a mode on a non-atomic write.
pub fn write_bytes(
    root: &Path,
    path: &str,
    data: &[u8],
    atomic: bool,
    mode: Option<u32>,
) -> Result<(), String> {
    let target = resolve(root, path)?;
    mkdir_parents(&target, mode.is_some_and(|m| m & 0o077 == 0))?;
    if atomic {
        // A FRESH tmp per write, created exclusively and never through a link: a
        // fixed `<name>.tmp` would follow whatever symlink sat at that name (a
        // write escaping the root) and be shared by concurrent writers, tearing
        // the target.
        let mut name = target.file_name().unwrap_or_default().to_os_string();
        name.push(format!(
            ".tmp.{}",
            fantastic_kernel::lifecycle::token_hex(4)
        ));
        let tmp = target.with_file_name(name);
        let mode = mode.or_else(|| sys::bits_to_keep(&target));
        if let Err(e) = write_new_with_mode(&tmp, data, mode) {
            let _ = sys::unlink(&tmp);
            return Err(e);
        }
        if let Err(e) = rename_replace(&tmp, &target) {
            let _ = sys::unlink(&tmp);
            return Err(io_error_str(&e, &target));
        }
        sync_parent_dir(&target).map_err(|e| io_error_str(&e, &target))?;
        Ok(())
    } else {
        if mode.is_some() {
            return Err(TEXTS.text("mode_needs_atomic").to_string());
        }
        std::fs::write(&target, data).map_err(|e| io_error_str(&e, &target))
    }
}

/// Open `tmp` exclusive and no-follow (mode `0o666` by default), `fchmod` it (a mode given), write `data`; the create and
/// its mode are [`sys::create_new_nofollow`].
fn write_new_with_mode(tmp: &Path, data: &[u8], mode: Option<u32>) -> Result<(), String> {
    use std::io::Write;
    let mut f = sys::create_new_nofollow(tmp, mode).map_err(|e| io_error_str(&e, tmp))?;
    f.write_all(data).map_err(|e| io_error_str(&e, tmp))?;
    // The bytes are on the disk before the name that publishes them exists.
    f.sync_all().map_err(|e| io_error_str(&e, tmp))
}

/// Makes a rename durable: the directory that now holds `path` is fsynced, so the
/// new name survives a power loss. A no-op on Windows (a directory has no fsync).
fn sync_parent_dir(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        let dir = match path.parent() {
            Some(p) if !p.as_os_str().is_empty() => p,
            _ => Path::new("."),
        };
        // A filesystem that cannot fsync a directory (EINVAL/ENOTSUP) has
        // nothing to sync; the rename already committed, so that is not a failure.
        match std::fs::File::open(dir)?.sync_all() {
            Err(e)
                if matches!(
                    fantastic_bundle::errno_of(&e),
                    Some(libc::EINVAL | libc::ENOTSUP | libc::EBADF)
                ) =>
            {
                Ok(())
            }
            r => r,
        }
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        Ok(())
    }
}

/// What [`read_private`] refused, nothing read: the entry it found is not a
/// private file. `mode` (its permission bits) and `uid` (its owner) say what it
/// IS, for the caller's own refusal text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotPrivate {
    /// The leaf that was opened (or the symlink standing in its place).
    pub path: PathBuf,
    /// Its permission bits (`S_IMODE`; on Windows synthesized from its DACL).
    pub mode: u32,
    /// Its owner (on Windows the owner SID's RID).
    pub uid: u32,
}

impl std::fmt::Display for NotPrivate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&TEXTS.render(
            "not_private",
            &[
                ("path", &self.path.display().to_string()),
                ("mode", &format!("{:o}", self.mode)),
                ("uid", &self.uid.to_string()),
            ],
        ))
    }
}

/// Why [`read_private`] read nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrivateReadError {
    /// The entry is not a private file.
    NotPrivate(NotPrivate),
    /// The clamp's text, or the `OSError` text (`FileNotFoundError` when
    /// absent).
    Os(String),
}

/// Read a PRIVATE file (a regular file owned by this
/// user with no group/other permission bits) through ONE open. `O_NOFOLLOW`
/// refuses a symlink in the leaf's place, and the OPEN DESCRIPTOR is what is
/// judged (`fstat`) and read, so nothing can swap the file between the check
/// and the read (an `lstat` of the path and then a read of the path again is a
/// window). `O_NONBLOCK` so a FIFO planted there cannot
/// hang the open — it is judged and refused like any other non-regular entry.
/// On Windows the same one open judges the handle's owner and DACL
/// ([`sys::open_private`]).
///
/// # Errors
/// [`PrivateReadError::NotPrivate`] (nothing read) when the entry is not
/// private; [`PrivateReadError::Os`] when it is absent or unreadable.
pub fn read_private(root: &Path, path: &str) -> Result<Vec<u8>, PrivateReadError> {
    use std::io::Read;
    let leaf = lexical_leaf(root, path).map_err(PrivateReadError::Os)?;
    let opened =
        sys::open_private(&leaf).map_err(|e| PrivateReadError::Os(io_error_str(&e, &leaf)))?;
    let mut f = match opened {
        sys::Private::File(f) => f,
        sys::Private::Not { mode, uid } => {
            return Err(PrivateReadError::NotPrivate(NotPrivate {
                path: leaf,
                mode,
                uid,
            }));
        }
    };
    let mut out = Vec::new();
    f.read_to_end(&mut out)
        .map_err(|e| PrivateReadError::Os(io_error_str(&e, &leaf)))?;
    Ok(out)
}

/// The dir's entries as resolved paths, sorted by name
/// (raw: exposure is the AGENT's `allow` list, not a disk concern).
///
/// # Errors
/// The `OSError` text when the walk fails.
pub fn list_dir(root: &Path, path: &str) -> Result<Vec<PathBuf>, String> {
    let target = resolve(root, path)?;
    let mut out: Vec<PathBuf> = Vec::new();
    for entry in std::fs::read_dir(&target).map_err(|e| io_error_str(&e, &target))? {
        out.push(entry.map_err(|e| io_error_str(&e, &target))?.path());
    }
    // Paths compare by their parts — all entries
    // share a parent, so this is the order of their names.
    out.sort_by(|a, b| sys::path_order(a, b));
    Ok(out)
}

/// Create a directory and its parents; an existing directory is accepted.
///
/// # Errors
/// The `OSError` text, naming the path whose `mkdir` failed.
pub fn mkdir(root: &Path, path: &str) -> Result<(), String> {
    let target = resolve(root, path)?;
    mkdir_p(&target, false)
}

/// Try the leaf, create the
/// parent on ENOENT and retry, and accept an existing DIRECTORY only. `private`: each one
/// made is open to this user alone ([`sys::create_private_dir`]).
fn mkdir_p(target: &Path, private: bool) -> Result<(), String> {
    let create = |d: &Path| {
        if private {
            sys::create_private_dir(d)
        } else {
            std::fs::create_dir(d)
        }
    };
    match create(target) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let Some(parent) = target.parent().filter(|p| p != &target) else {
                return Err(io_error_str(&e, target));
            };
            mkdir_p(parent, private)?;
            match create(target) {
                Ok(()) => Ok(()),
                Err(e) => exists_as_dir(&e, target),
            }
        }
        Err(e) => exists_as_dir(&e, target),
    }
}

/// `exist_ok=True` accepts an existing DIRECTORY and nothing else — a file under
/// the name keeps its `FileExistsError`.
fn exists_as_dir(e: &std::io::Error, target: &Path) -> Result<(), String> {
    if target.is_dir() {
        Ok(())
    } else {
        Err(io_error_str(e, target))
    }
}

/// The parent-dir creation every write does first (`target.parent.mkdir`).
fn mkdir_parents(target: &Path, private: bool) -> Result<(), String> {
    match target.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => mkdir_p(parent, private),
        _ => Ok(()),
    }
}

/// The path a name itself is at: a symlink's own ([`lexical_leaf`]), never what it
/// points to; anything else resolved.
fn own_path(root: &Path, path: &str) -> Result<PathBuf, String> {
    if is_symlink(root, path)? {
        lexical_leaf(root, path)
    } else {
        resolve(root, path)
    }
}

/// Both ends clamped, new parents created. A symlink at either end is the link
/// itself, as in [`remove`]: it moves, or is replaced, and its target stays.
///
/// # Errors
/// The `OSError` text, in its two-filename form.
pub fn rename(root: &Path, old: &str, new: &str) -> Result<(), String> {
    let o = own_path(root, old)?;
    let n = own_path(root, new)?;
    // a link renamed onto its own target would replace the file with a link to
    // itself: they are one file, and a file renamed to itself stays
    if o != n && resolve(root, old)? == n {
        return Ok(());
    }
    mkdir_parents(&n, false)?;
    let fail = |e: std::io::Error| match fantastic_bundle::errno_of(&e) {
        Some(errno) => os_error_str2(errno, &o.to_string_lossy(), &n.to_string_lossy()),
        None => e.to_string(),
    };
    // A regular file's bytes reach the disk before its new name exists, and the
    // new name's directory is synced after: a crash leaves the old name or the
    // whole new file, never a renamed empty one.
    if std::fs::symlink_metadata(&o).is_ok_and(|m| m.file_type().is_file()) {
        std::fs::OpenOptions::new()
            .read(true)
            .open(&o)
            .and_then(|f| f.sync_all())
            .map_err(fail)?;
    }
    std::fs::rename(&o, &n).map_err(fail)?;
    sync_parent_dir(&n).map_err(fail)
}

/// Delete a file, an empty dir, or (recursive) a dir tree.
///
/// A symlink is UNLINKED, never followed: the leaf is probed before `resolve()`
/// follows it, so deleting a link leaves its target alone and a dangling link is
/// still a deletable name.
///
/// # Errors
/// The `OSError` text.
pub fn remove(root: &Path, path: &str, recursive: bool) -> Result<(), String> {
    let leaf = lexical_leaf(root, path)?;
    if std::fs::symlink_metadata(&leaf).is_ok_and(|m| m.file_type().is_symlink()) {
        return sys::unlink(&leaf).map_err(|e| io_error_str(&e, &leaf));
    }
    let target = resolve(root, path)?;
    if target.is_dir() {
        if recursive {
            rmtree(&target)
        } else {
            std::fs::remove_dir(&target).map_err(|e| io_error_str(&e, &target))
        }
    } else {
        sys::unlink(&target).map_err(|e| io_error_str(&e, &target))
    }
}

/// Recurse into real dirs, unlink everything else, then
/// `rmdir` the dir itself, so every failure names the path that failed.
fn rmtree(target: &Path) -> Result<(), String> {
    for entry in std::fs::read_dir(target).map_err(|e| io_error_str(&e, target))? {
        let sub = entry.map_err(|e| io_error_str(&e, target))?.path();
        let is_real_dir = std::fs::symlink_metadata(&sub)
            .map(|m| m.is_dir() && !m.file_type().is_symlink())
            .unwrap_or(false);
        if is_real_dir {
            rmtree(&sub)?;
        } else {
            sys::unlink(&sub).map_err(|e| io_error_str(&e, &sub))?;
        }
    }
    std::fs::remove_dir(target).map_err(|e| io_error_str(&e, target))
}

/// Follows symlinks, so a dangling one reports absent.
///
/// # Errors
/// The clamp's text.
pub fn exists(root: &Path, path: &str) -> Result<bool, String> {
    Ok(resolve(root, path)?.exists())
}

/// Follows symlinks.
///
/// # Errors
/// The clamp's text.
pub fn is_dir(root: &Path, path: &str) -> Result<bool, String> {
    Ok(resolve(root, path)?.is_dir())
}

/// Follows symlinks.
///
/// # Errors
/// The clamp's text.
pub fn is_file(root: &Path, path: &str) -> Result<bool, String> {
    Ok(resolve(root, path)?.is_file())
}

/// The name of one entry, as `Path.name` gives it.
#[must_use]
pub fn file_name(p: &Path) -> String {
    p.file_name()
        .unwrap_or_else(|| OsStr::new(""))
        .to_string_lossy()
        .into_owned()
}

/// The commit of an atomic write: `tmp` renamed over `target`. Windows can
/// refuse the replace while another handle (a watcher, a reader) holds the
/// target open for a moment, so a transient refusal is retried; see
/// [`rename_replace_with`].
fn rename_replace(tmp: &Path, target: &Path) -> std::io::Result<()> {
    rename_replace_with(|| std::fs::rename(tmp, target), RENAME_TRIES, RENAME_PAUSE)
}

/// Attempts the atomic commit makes before it gives up.
const RENAME_TRIES: u32 = 8;
/// Pause between two attempts: 7 pauses, under a second in all.
const RENAME_PAUSE: std::time::Duration = std::time::Duration::from_millis(50);

/// Runs `op` up to `tries` times. Only a transient refusal is tried again (see
/// [`transient_rename_error`]); any other error is returned at once.
fn rename_replace_with(
    mut op: impl FnMut() -> std::io::Result<()>,
    tries: u32,
    pause: std::time::Duration,
) -> std::io::Result<()> {
    let mut left = tries.max(1);
    loop {
        match op() {
            Ok(()) => return Ok(()),
            Err(e) if left > 1 && transient_rename_error(&e) => {
                left -= 1;
                std::thread::sleep(pause);
            }
            Err(e) => return Err(e),
        }
    }
}

/// A refusal that another handle on the target can clear: access denied, a
/// sharing violation or a lock violation (Windows `ERROR_ACCESS_DENIED` 5,
/// `ERROR_SHARING_VIOLATION` 32, `ERROR_LOCK_VIOLATION` 33). The raw codes are
/// read on Windows only; elsewhere `PermissionDenied` is the whole test.
fn transient_rename_error(e: &std::io::Error) -> bool {
    if e.kind() == std::io::ErrorKind::PermissionDenied {
        return true;
    }
    cfg!(windows) && matches!(e.raw_os_error(), Some(5 | 32 | 33))
}

#[cfg(test)]
mod rename_tests {
    use super::*;
    use std::cell::Cell;
    use std::io::{Error, ErrorKind};
    use std::time::Duration;

    fn denied() -> std::io::Result<()> {
        Err(Error::from(ErrorKind::PermissionDenied))
    }

    #[test]
    fn rename_retries_transient_denial_then_succeeds() {
        let calls = Cell::new(0u32);
        let r = rename_replace_with(
            || {
                calls.set(calls.get() + 1);
                if calls.get() < 3 {
                    denied()
                } else {
                    Ok(())
                }
            },
            RENAME_TRIES,
            Duration::ZERO,
        );
        assert!(r.is_ok());
        assert_eq!(calls.get(), 3);
    }

    #[test]
    fn rename_gives_up_after_bounded_tries() {
        let calls = Cell::new(0u32);
        let r = rename_replace_with(
            || {
                calls.set(calls.get() + 1);
                denied()
            },
            4,
            Duration::ZERO,
        );
        assert_eq!(r.unwrap_err().kind(), ErrorKind::PermissionDenied);
        assert_eq!(calls.get(), 4);
    }

    #[test]
    fn rename_does_not_retry_other_errors() {
        let calls = Cell::new(0u32);
        let r = rename_replace_with(
            || {
                calls.set(calls.get() + 1);
                Err(Error::from(ErrorKind::NotFound))
            },
            RENAME_TRIES,
            Duration::ZERO,
        );
        assert_eq!(r.unwrap_err().kind(), ErrorKind::NotFound);
        assert_eq!(calls.get(), 1);
    }

    #[test]
    fn write_bytes_atomic_leaves_no_tmp_on_rename_failure() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        // a non-empty directory where the file should land: the rename fails
        std::fs::create_dir_all(root.join("d/blocker")).unwrap();
        std::fs::write(root.join("d/blocker/keep"), b"x").unwrap();
        assert!(write_bytes(root, "d/blocker", b"new", true, None).is_err());
        let leaked: Vec<_> = std::fs::read_dir(root.join("d"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.contains(".tmp."))
            .collect();
        assert!(leaked.is_empty(), "leaked tmp: {leaked:?}");
    }
}
