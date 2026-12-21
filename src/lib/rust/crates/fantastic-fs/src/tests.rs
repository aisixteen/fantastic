//! Unit tests of the clamped disk surface: the clamp's refusals and their exact
//! texts, the atomic write and its mode, and the private-file read. Moved here
//! with the code from the file bundle (#920). Every text pinned here is exact.

use super::*;
use crate::test_support::{mode_of, own_uid, set_mode};
use fantastic_kernel::test_support::symlink;

#[test]
fn resolve_refuses_escape() {
    let tmp = tempfile::TempDir::new().unwrap();
    let err = resolve(tmp.path(), "../escape").unwrap_err();
    assert!(
        err.starts_with("fs: path '../escape' escapes root"),
        "{err}"
    );
}

#[test]
fn resolve_keeps_subpath() {
    let tmp = tempfile::TempDir::new().unwrap();
    let p = resolve(tmp.path(), "sub/inner.txt").unwrap();
    assert!(p.starts_with(fantastic_bundle::realpath(tmp.path()).unwrap()));
    assert!(p.ends_with("sub/inner.txt"));
}

#[test]
fn resolve_refuses_absolute_path() {
    // Resolution refuses ANY leading '/', re-rooting nothing.
    let tmp = tempfile::TempDir::new().unwrap();
    let err = resolve(tmp.path(), "/etc/passwd").unwrap_err();
    assert!(
        err.starts_with("fs: path '/etc/passwd' escapes root"),
        "{err}"
    );
}

/// `escapes` says the clamp refused the PATH itself (#1287): absolute, `..` out of
/// the root, a symlink pointing out — never a path inside it.
#[test]
fn escapes_names_the_paths_the_clamp_refuses() {
    let tmp = tempfile::TempDir::new().unwrap();
    let root = tmp.path().join("root");
    std::fs::create_dir_all(&root).unwrap();
    symlink(tmp.path(), root.join("out")).unwrap();
    assert!(escapes(&root, "/etc/passwd"));
    assert!(escapes(&root, "../escape"));
    assert!(escapes(&root, "a/../../escape"));
    assert!(escapes(&root, "out/x"));
    assert!(!escapes(&root, "sub/inner.txt"));
    assert!(!escapes(&root, "sub/../inner.txt"));
    assert!(!escapes(&root, ""));
}

#[test]
fn an_atomic_write_with_a_mode_creates_exactly_those_bits() {
    let tmp = tempfile::TempDir::new().unwrap();
    write_bytes(tmp.path(), "d/secret.yaml", b"k: v\n", true, Some(0o600)).unwrap();
    let p = tmp.path().join("d/secret.yaml");
    assert_eq!(std::fs::read(&p).unwrap(), b"k: v\n");
    assert_eq!(mode_of(&p).unwrap() & 0o777, 0o600);
    let names = |d: &std::path::Path| -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(d)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    };
    assert_eq!(names(&tmp.path().join("d")), ["secret.yaml"], "no tmp left");
    // a rewrite replaces it, the bits held
    write_bytes(tmp.path(), "d/secret.yaml", b"k: w\n", true, Some(0o600)).unwrap();
    assert_eq!(std::fs::read(&p).unwrap(), b"k: w\n");
    assert_eq!(mode_of(&p).unwrap() & 0o777, 0o600);
    // `ValueError("fs: `mode` needs an atomic write")`
    assert_eq!(
        write_bytes(tmp.path(), "x", b"", false, Some(0o600)).unwrap_err(),
        "fs: `mode` needs an atomic write"
    );
}

/// `read_private` opens ONCE (`O_NOFOLLOW`) and judges
/// the open descriptor — regular, this user's, no group/other bits — before
/// reading it, so no swap can land between the check and the read. A symlink in
/// the leaf's place, a widened mode and a FIFO ([`read_private_refuses_a_fifo`])
/// are refused (`NotPrivate`, nothing read); an absent file gives the
/// `FileNotFoundError` text.
#[test]
fn read_private_judges_the_open_descriptor_it_reads() {
    let tmp = tempfile::TempDir::new().unwrap();
    let secret = tmp.path().join("s.yaml");
    std::fs::write(&secret, b"k: v\n").unwrap();
    let chmod = |m: u32| set_mode(&secret, m).unwrap();
    chmod(0o600);
    assert_eq!(read_private(tmp.path(), "s.yaml").unwrap(), b"k: v\n");
    chmod(0o644);
    match read_private(tmp.path(), "s.yaml") {
        Err(PrivateReadError::NotPrivate(np)) => {
            assert_eq!((np.mode, np.uid), (0o644, own_uid()));
        }
        other => panic!("a widened mode is refused: {other:?}"),
    }
    chmod(0o600);
    symlink(&secret, tmp.path().join("link.yaml")).unwrap();
    assert!(matches!(
        read_private(tmp.path(), "link.yaml"),
        Err(PrivateReadError::NotPrivate(_))
    ));
    match read_private(tmp.path(), "absent.yaml") {
        Err(PrivateReadError::Os(e)) => {
            assert!(
                e.starts_with("[Errno 2] No such file or directory: "),
                "{e}"
            );
        }
        other => panic!("an absent file: {other:?}"),
    }
}

/// A FIFO in the leaf's place is judged and refused, never a hang on the open
/// (`O_NONBLOCK`). Unix only: Windows has no FIFO in a directory.
#[cfg(unix)]
#[test]
fn read_private_refuses_a_fifo() {
    let tmp = tempfile::TempDir::new().unwrap();
    sys::mkfifo(&tmp.path().join("pipe")).unwrap();
    assert!(matches!(
        read_private(tmp.path(), "pipe"),
        Err(PrivateReadError::NotPrivate(_))
    ));
}

#[test]
fn resolve_dot_dot_after_descent_is_ok() {
    // a/b/.. resolves to root/a — still inside.
    let tmp = tempfile::TempDir::new().unwrap();
    let p = resolve(tmp.path(), "a/b/../leaf.txt").unwrap();
    assert!(p.starts_with(fantastic_bundle::realpath(tmp.path()).unwrap()));
}

#[test]
fn root_escape_error_text_is_exact() {
    // The running-dir law, in its fixed words, quoting the CONFIGURED root.
    let base = tempfile::TempDir::new().unwrap();
    let b = base.path();
    assert!(resolve_root(".fantastic", b).is_ok());
    assert!(resolve_root("sub/dir", b).is_ok());
    assert!(resolve_root(&b.join("served").display().to_string(), b).is_ok());
    assert_eq!(
        resolve_root("/", b).unwrap_err(),
        "fs: root '/' escapes the running dir"
    );
    assert_eq!(
        resolve_root("../x", b).unwrap_err(),
        "fs: root '../x' escapes the running dir"
    );
}

#[test]
fn root_symlink_pointing_outside_the_running_dir_refuses() {
    // The clamp resolves symlinks on BOTH sides; a lexical compare used
    // to admit an outward symlinked root.
    let base = tempfile::TempDir::new().unwrap();
    let outside = tempfile::TempDir::new().unwrap();
    symlink(outside.path(), base.path().join("out")).unwrap();
    assert_eq!(
        resolve_root("out", base.path()).unwrap_err(),
        "fs: root 'out' escapes the running dir"
    );
}

#[test]
fn tilde_root_is_literal_not_home() {
    // `fs` never expands `~`; the name is a directory.
    let base = tempfile::TempDir::new().unwrap();
    let resolved = resolve_root("~/projects", base.path()).unwrap();
    assert_eq!(
        resolved,
        fantastic_bundle::realpath(base.path())
            .unwrap()
            .join("~/projects")
    );
}

#[test]
fn an_atomic_write_never_follows_a_planted_tmp_link() {
    // A symlink at `<name>.tmp` pointing outside the root is never written
    // through: each write stages in a fresh, exclusively created tmp.
    let tmp = tempfile::TempDir::new().unwrap();
    let outside = tmp.path().join("outside.txt");
    std::fs::write(&outside, b"keep").unwrap();
    let root = tmp.path().join("root");
    std::fs::create_dir(&root).unwrap();
    symlink(&outside, root.join("f.txt.tmp")).unwrap();
    for mode in [None, Some(0o600)] {
        write_bytes(&root, "f.txt", b"new", true, mode).unwrap();
        assert_eq!(std::fs::read(&outside).unwrap(), b"keep");
        assert_eq!(std::fs::read(root.join("f.txt")).unwrap(), b"new");
    }
}

#[test]
fn absolute_path_inside_root_refusal_names_relative_form() {
    let tmp = tempfile::TempDir::new().unwrap();
    let root = fantastic_bundle::realpath(tmp.path()).unwrap().join("wt-x");
    std::fs::create_dir_all(&root).unwrap();
    let abs = root.join("a.rs").display().to_string();
    let err = resolve(&root, &abs).unwrap_err();
    assert!(err.contains("escapes root"), "{err}");
    assert!(
        err.contains(&format!(
            "paths are relative to the root {}",
            root.display()
        )),
        "{err}"
    );
    assert!(err.ends_with("e.g. a.rs"), "{err}");
}

#[test]
fn redundant_leading_root_segment_not_found_suggests_stripped_path() {
    let tmp = tempfile::TempDir::new().unwrap();
    let root = fantastic_bundle::realpath(tmp.path()).unwrap().join("wt-x");
    std::fs::create_dir_all(&root).unwrap();
    let hint = not_found_hint(&root, "wt-x/a.rs");
    assert!(
        hint.contains(&format!(
            "paths are relative to the root {}",
            root.display()
        )),
        "{hint}"
    );
    assert!(hint.ends_with("e.g. a.rs"), "{hint}");
}

#[test]
fn outside_path_refusal_names_root_without_suggestion() {
    let tmp = tempfile::TempDir::new().unwrap();
    let root = fantastic_bundle::realpath(tmp.path()).unwrap().join("wt-x");
    std::fs::create_dir_all(&root).unwrap();
    let err = resolve(&root, "../escape").unwrap_err();
    assert!(
        err.contains(&format!(
            "paths are relative to the root {}",
            root.display()
        )),
        "{err}"
    );
    assert!(!err.contains("e.g."), "{err}");
}

#[test]
fn rename_commits_a_file_and_a_directory_with_the_names_synced() {
    let tmp = tempfile::TempDir::new().unwrap();
    let root = tmp.path();
    write_bytes(root, "a.txt", b"one", true, None).unwrap();
    rename(root, "a.txt", "sub/deeper/b.txt").unwrap();
    assert!(!root.join("a.txt").exists());
    assert_eq!(
        std::fs::read(root.join("sub/deeper/b.txt")).unwrap(),
        b"one"
    );
    rename(root, "sub", "moved").unwrap();
    assert_eq!(
        std::fs::read(root.join("moved/deeper/b.txt")).unwrap(),
        b"one"
    );
    // a refused rename names both ends and leaves the source
    let err = rename(root, "missing", "x").unwrap_err();
    assert!(err.contains("missing"), "{err}");
}

#[cfg(unix)]
#[test]
fn rename_moves_a_read_only_file() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::TempDir::new().unwrap();
    let root = tmp.path();
    std::fs::write(root.join("ro.txt"), b"x").unwrap();
    std::fs::set_permissions(root.join("ro.txt"), std::fs::Permissions::from_mode(0o444)).unwrap();
    rename(root, "ro.txt", "moved.txt").unwrap();
    assert_eq!(std::fs::read(root.join("moved.txt")).unwrap(), b"x");
}

#[test]
fn an_atomic_write_replaces_the_target_and_leaves_no_tmp() {
    let tmp = tempfile::TempDir::new().unwrap();
    let root = tmp.path();
    write_bytes(root, "d/f", b"old", true, None).unwrap();
    write_bytes(root, "d/f", b"new", true, None).unwrap();
    assert_eq!(std::fs::read(root.join("d/f")).unwrap(), b"new");
    let names: Vec<_> = std::fs::read_dir(root.join("d"))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names.len(), 1, "{names:?}");
}

/// #1325: a rewrite replaces the file under its name, and the new file keeps the
/// permission bits of the one it replaces.
#[cfg(unix)]
#[test]
fn an_atomic_rewrite_keeps_the_permissions_of_the_file() {
    let tmp = tempfile::TempDir::new().unwrap();
    let root = tmp.path();
    for (name, mode) in [("run.sh", 0o755), ("private", 0o600)] {
        write_bytes(root, name, b"old", true, None).unwrap();
        set_mode(root.join(name), mode).unwrap();
        write_bytes(root, name, b"new", true, None).unwrap();
        assert_eq!(std::fs::read(root.join(name)).unwrap(), b"new");
        assert_eq!(mode_of(root.join(name)).unwrap(), mode, "{name}");
    }
}

/// #1325: `rename` acts on a link itself at both ends, as `remove` does: the file behind it
/// stays where it is.
#[test]
fn rename_moves_and_replaces_a_link_never_the_file_behind_it() {
    let tmp = tempfile::TempDir::new().unwrap();
    let root = tmp.path();
    std::fs::write(root.join("release-1"), b"one").unwrap();
    symlink("release-1", root.join("current")).unwrap();
    rename(root, "current", "previous").unwrap();
    assert_eq!(std::fs::read(root.join("release-1")).unwrap(), b"one");
    assert!(is_symlink(root, "previous").unwrap());
    assert!(!is_symlink(root, "current").unwrap());
    // onto its own target: one file, and it keeps its bytes
    rename(root, "previous", "release-1").unwrap();
    assert_eq!(std::fs::read(root.join("release-1")).unwrap(), b"one");
    // onto a link: the link is replaced, its target is not
    std::fs::write(root.join("new"), b"two").unwrap();
    rename(root, "new", "previous").unwrap();
    assert_eq!(std::fs::read(root.join("release-1")).unwrap(), b"one");
    assert!(!is_symlink(root, "previous").unwrap());
    assert_eq!(std::fs::read(root.join("previous")).unwrap(), b"two");
}
