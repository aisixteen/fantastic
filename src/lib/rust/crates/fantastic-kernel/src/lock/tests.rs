//! Unit tests for [`crate::lock`].

use super::*;
use tempfile::TempDir;

#[test]
fn pid_alive_self_returns_true() {
    let me = std::process::id();
    assert!(pid_alive(me));
}

#[test]
fn pid_alive_clearly_dead_returns_false() {
    // A very high pid unlikely to exist.
    let probably_dead = u32::MAX - 1;
    assert!(!pid_alive(probably_dead));
}

#[test]
fn pid_zero_is_not_alive() {
    // `pid <= 0` is dead, no syscall at all — unlike
    // unix `kill(0, 0)`, which signals the CALLER'S OWN process group and
    // would read back as "alive" without the explicit `pid == 0` guard.
    assert!(!pid_alive(0));
}

#[test]
fn acquire_writes_lock_file() {
    let tmp = TempDir::new().unwrap();
    let path = acquire(&tmp.path().join(".fantastic")).unwrap();
    assert!(path.exists());
    let raw = std::fs::read_to_string(&path).unwrap();
    let lock: LockFile = parse_lock(&raw).unwrap();
    assert_eq!(lock.pid, std::process::id());
}

#[test]
fn acquire_refuses_when_live_pid_holds() {
    let tmp = TempDir::new().unwrap();
    // Pretend a live process (ourselves) owns the lock.
    acquire(&tmp.path().join(".fantastic")).unwrap();
    let err = acquire(&tmp.path().join(".fantastic")).unwrap_err();
    match err {
        KernelError::LockHeld { pid } => assert_eq!(pid, std::process::id()),
        other => panic!("expected LockHeld, got {other:?}"),
    }
}

#[test]
fn a_live_pid_without_the_flock_is_taken_over() {
    // The pid in the file is for the message, never the decision: a file naming
    // a live pid that holds no flock (its holder is gone, the pid reused) is
    // taken over.
    let tmp = TempDir::new().unwrap();
    let lock_path = tmp.path().join(crate::persistence::LOCK_PATH);
    std::fs::create_dir_all(lock_path.parent().unwrap()).unwrap();
    std::fs::write(&lock_path, format!("pid: {}\n", std::process::id())).unwrap();
    acquire(&tmp.path().join(".fantastic")).unwrap();
    let raw = std::fs::read_to_string(&lock_path).unwrap();
    assert_eq!(raw, format!("pid: {}\n", std::process::id()));
    release(&tmp.path().join(".fantastic")).unwrap();
}

#[test]
fn acquire_leaves_no_staged_file() {
    let tmp = TempDir::new().unwrap();
    let names = || {
        let mut v: Vec<String> = std::fs::read_dir(tmp.path().join(".fantastic"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    };
    acquire(&tmp.path().join(".fantastic")).unwrap();
    assert_eq!(names(), ["lock.yaml"]);
    assert!(acquire(&tmp.path().join(".fantastic")).is_err());
    assert_eq!(names(), ["lock.yaml"]);
    release(&tmp.path().join(".fantastic")).unwrap();
}

#[test]
fn release_lets_the_next_acquire_in() {
    let tmp = TempDir::new().unwrap();
    acquire(&tmp.path().join(".fantastic")).unwrap();
    release(&tmp.path().join(".fantastic")).unwrap();
    acquire(&tmp.path().join(".fantastic")).unwrap();
    release(&tmp.path().join(".fantastic")).unwrap();
}

#[test]
fn two_racing_acquisitions_exactly_one_wins() {
    // Two acquisitions racing in one dir: each racer opens its own descriptor,
    // and flock excludes descriptors of one process as it excludes processes —
    // so every
    // round, on a fresh dir and over a dead holder's lock alike, exactly one
    // wins and the other is refused. On a fresh dir the refusal names the
    // winner's pid; over a dead lock it may name the dead pid (the winner
    // holds the dead file while it replaces it).
    for planted in [None, Some("pid: 4294967294\n")] {
        for _ in 0..20 {
            let tmp = TempDir::new().unwrap();
            if let Some(body) = planted {
                let lock_path = tmp.path().join(crate::persistence::LOCK_PATH);
                std::fs::create_dir_all(lock_path.parent().unwrap()).unwrap();
                std::fs::write(&lock_path, body).unwrap();
            }
            let gate = std::sync::Barrier::new(2);
            let results: Vec<KernelResult<PathBuf>> = std::thread::scope(|s| {
                let racers: Vec<_> = (0..2)
                    .map(|_| {
                        s.spawn(|| {
                            gate.wait();
                            acquire(&tmp.path().join(".fantastic"))
                        })
                    })
                    .collect();
                racers.into_iter().map(|r| r.join().unwrap()).collect()
            });
            let won = results.iter().filter(|r| r.is_ok()).count();
            assert_eq!(won, 1, "{results:?}");
            for r in &results {
                if let Err(e) = r {
                    assert!(
                        matches!(e, KernelError::LockHeld { pid }
                            if planted.is_some() || *pid == std::process::id()),
                        "{e:?}"
                    );
                }
            }
            release(&tmp.path().join(".fantastic")).unwrap();
        }
    }
}

#[test]
fn acquire_overwrites_stale_lock() {
    let tmp = TempDir::new().unwrap();
    // Plant a stale lock with a clearly-dead PID.
    let lock_path = tmp.path().join(crate::persistence::LOCK_PATH);
    std::fs::create_dir_all(lock_path.parent().unwrap()).unwrap();
    std::fs::write(&lock_path, r#"{"pid": 4294967294}"#).unwrap();
    let acquired = acquire(&tmp.path().join(".fantastic")).unwrap();
    assert_eq!(acquired, lock_path);
    let raw = std::fs::read_to_string(&lock_path).unwrap();
    let lock: LockFile = parse_lock(&raw).unwrap();
    assert_eq!(lock.pid, std::process::id());
}

#[test]
fn release_removes_file() {
    let tmp = TempDir::new().unwrap();
    let path = acquire(&tmp.path().join(".fantastic")).unwrap();
    assert!(path.exists());
    release(&tmp.path().join(".fantastic")).unwrap();
    assert!(!path.exists());
}

#[test]
fn release_when_missing_is_noop() {
    let tmp = TempDir::new().unwrap();
    release(&tmp.path().join(".fantastic")).unwrap();
}

#[test]
fn release_keeps_a_malformed_lock() {
    // Reading the lock returns `None` on ANY parse
    // failure, so the pid never matches ours and the
    // file is left ALONE — release must never blindly `remove_file` a lock it
    // could not verify it owns.
    let tmp = TempDir::new().unwrap();
    let lock_path = tmp.path().join(crate::persistence::LOCK_PATH);
    std::fs::create_dir_all(lock_path.parent().unwrap()).unwrap();
    std::fs::write(&lock_path, "{NOT_JSON").unwrap();
    release(&tmp.path().join(".fantastic")).unwrap();
    assert!(lock_path.exists(), "a malformed lock survives release()");
}

#[test]
fn lock_held_text_is_exact() {
    // The exact 3 lines — `RCLI/src/main.rs`
    // prints this as `[kernel] {e}`, never the generic error wrapper.
    let err = KernelError::LockHeld { pid: 4242 };
    assert_eq!(
        err.to_string(),
        "another fantastic owns this dir: pid=4242\n  \
         -> kill it:  kill 4242\n  \
         -> or, if stale, remove the lock:  rm .fantastic/lock.yaml"
    );
}

#[test]
fn lock_bytes_are_a_yaml_pid_mapping() {
    // The file is exactly `pid: <n>`, a YAML block mapping.
    let tmp = TempDir::new().unwrap();
    let path = acquire(&tmp.path().join(".fantastic")).unwrap();
    let raw = std::fs::read_to_string(&path).unwrap();
    assert_eq!(raw, format!("pid: {}\n", std::process::id()));
}

#[test]
fn current_holder_returns_pid() {
    let tmp = TempDir::new().unwrap();
    assert!(current_holder(&tmp.path().join(".fantastic"))
        .unwrap()
        .is_none());
    acquire(&tmp.path().join(".fantastic")).unwrap();
    let pid = current_holder(&tmp.path().join(".fantastic"))
        .unwrap()
        .expect("locked");
    assert_eq!(pid, std::process::id());
}

#[test]
fn held_names_the_holder_while_the_flock_is_held() {
    let tmp = TempDir::new().unwrap();
    assert_eq!(
        held(&tmp.path().join(".fantastic")).unwrap(),
        None,
        "no lock file"
    );
    acquire(&tmp.path().join(".fantastic")).unwrap();
    assert_eq!(
        held(&tmp.path().join(".fantastic")).unwrap(),
        Some(std::process::id())
    );
    // the probe took nothing: the holder still holds, a second acquire is refused
    assert!(matches!(
        acquire(&tmp.path().join(".fantastic")).unwrap_err(),
        KernelError::LockHeld { .. }
    ));
    release(&tmp.path().join(".fantastic")).unwrap();
    assert_eq!(
        held(&tmp.path().join(".fantastic")).unwrap(),
        None,
        "after release"
    );
}

#[test]
fn held_is_none_for_a_live_pid_without_the_flock() {
    // A file a dead holder left, naming a pid that is alive (reused): not held.
    let tmp = TempDir::new().unwrap();
    let lock_path = tmp.path().join(crate::persistence::LOCK_PATH);
    std::fs::create_dir_all(lock_path.parent().unwrap()).unwrap();
    std::fs::write(&lock_path, format!("pid: {}\n", std::process::id())).unwrap();
    assert!(pid_alive(std::process::id()));
    assert_eq!(held(&tmp.path().join(".fantastic")).unwrap(), None);
    // and the probe left it takeable
    acquire(&tmp.path().join(".fantastic")).unwrap();
    release(&tmp.path().join(".fantastic")).unwrap();
}

/// A state folder whose `lock.yaml` is `body`, and the lock file's path.
fn planted(body: &str) -> (TempDir, PathBuf, PathBuf) {
    let tmp = TempDir::new().unwrap();
    let state = tmp.path().join(".fantastic");
    std::fs::create_dir_all(&state).unwrap();
    let lock_path = state.join(crate::persistence::LOCK_FILE);
    std::fs::write(&lock_path, body).unwrap();
    (tmp, state, lock_path)
}

/// The names in `dir`, sorted.
fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

/// The path and the cause of a [`KernelError::LockIo`]; any other answer fails the test.
fn lock_io<T: std::fmt::Debug>(got: KernelResult<T>) -> (PathBuf, std::io::Error) {
    match got {
        Err(KernelError::LockIo { path, source }) => (path, source),
        other => panic!("expected LockIo, got {other:?}"),
    }
}

#[test]
fn a_held_lock_that_names_no_pid_refuses_as_malformed_and_stays() {
    // The flock decides, the pid is for the text: a file held by a live opener but
    // with no pid in it still refuses, and every reader says why.
    let (_tmp, state, lock_path) = planted("{NOT_YAML");
    let holder = File::open(&lock_path).unwrap();
    sys::try_flock_exclusive(&holder).unwrap();

    let (path, source) = lock_io(acquire(&state));
    assert_eq!(path, Path::new(crate::persistence::LOCK_PATH));
    assert_eq!(source.kind(), ErrorKind::InvalidData);
    assert_eq!(source.to_string(), "lock.yaml malformed");
    let (path, source) = lock_io(held(&state));
    assert_eq!(path, lock_path);
    assert_eq!(source.to_string(), "lock.yaml malformed");

    assert_eq!(names(&state), ["lock.yaml"], "no staged file is left");
    assert_eq!(std::fs::read_to_string(&lock_path).unwrap(), "{NOT_YAML");
}

#[test]
fn current_holder_refuses_a_lock_it_cannot_read_or_parse() {
    let (_tmp, state, lock_path) = planted("pid: not a number\n");
    let (path, source) = lock_io(current_holder(&state));
    assert_eq!(path, lock_path);
    assert_eq!(source.kind(), ErrorKind::InvalidData);
    assert_eq!(source.to_string(), "lock.yaml malformed");

    // a folder of that name is there, and no text can be read from it
    std::fs::remove_file(&lock_path).unwrap();
    std::fs::create_dir(&lock_path).unwrap();
    assert_eq!(lock_io(current_holder(&state)).0, lock_path);
}

#[test]
fn acquire_refuses_a_state_folder_it_cannot_make() {
    let tmp = TempDir::new().unwrap();
    let state = tmp.path().join("taken");
    std::fs::write(&state, "a file").unwrap();
    assert_eq!(lock_io(acquire(&state)).0, state.join("lock.yaml"));
    assert_eq!(std::fs::read_to_string(&state).unwrap(), "a file");
}

#[test]
fn a_folder_named_lock_yaml_refuses_acquire_and_leaves_no_staged_file() {
    let tmp = TempDir::new().unwrap();
    let state = tmp.path().join(".fantastic");
    let lock_path = state.join("lock.yaml");
    std::fs::create_dir_all(&lock_path).unwrap();
    assert_eq!(lock_io(acquire(&state)).0, lock_path);
    assert!(lock_path.is_dir(), "what was there is untouched");
    assert_eq!(names(&state), ["lock.yaml"]);
    // the refusal took no lock: there is nothing of ours to release
    release(&state).unwrap();
    assert!(lock_path.is_dir());
}

#[test]
fn a_lock_that_cannot_be_opened_is_an_error_not_a_free_lock() {
    // A link that leads to itself: the name is taken, and it opens for nobody.
    let tmp = TempDir::new().unwrap();
    let state = tmp.path().join(".fantastic");
    std::fs::create_dir_all(&state).unwrap();
    let lock_path = state.join("lock.yaml");
    crate::test_support::symlink("lock.yaml", &lock_path).unwrap();
    for (path, source) in [lock_io(acquire(&state)), lock_io(held(&state))] {
        assert_eq!(path, lock_path);
        assert_ne!(source.kind(), ErrorKind::NotFound, "{source}");
    }
    assert_eq!(names(&state), ["lock.yaml"], "no staged file is left");
}

#[test]
fn publishing_a_staged_file_that_is_gone_is_an_error_and_makes_no_lock() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("lock.yaml");
    let (named, source) = lock_io(publish(&tmp.path().join("lock.yaml.tmp.00"), &path));
    assert_eq!(named, path);
    assert_eq!(source.kind(), ErrorKind::NotFound);
    assert!(!path.exists());
}

#[test]
fn a_lock_that_is_a_link_to_nowhere_is_an_error_not_an_endless_retry() {
    // The name is taken at the link and leads nowhere at the open, and the next try
    // would find it the same: a refusal, with the link left as it was.
    let tmp = TempDir::new().unwrap();
    let state = tmp.path().join(".fantastic");
    std::fs::create_dir_all(&state).unwrap();
    let lock_path = state.join("lock.yaml");
    crate::test_support::symlink("gone", &lock_path).unwrap();
    // on its own thread: an acquire that never returns fails here, and does not hang the run
    let (tx, rx) = std::sync::mpsc::channel();
    let dir = state.clone();
    std::thread::spawn(move || tx.send(acquire(&dir)));
    let got = rx
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("acquire returns");
    let (path, source) = lock_io(got);
    assert_eq!(path, lock_path);
    assert_eq!(source.kind(), ErrorKind::NotFound);
    assert_eq!(names(&state), ["lock.yaml"], "no staged file is left");
    assert_eq!(std::fs::read_link(&lock_path).unwrap(), Path::new("gone"));
    // the refusal took no lock, and once the link is gone the folder locks as any other
    release(&state).unwrap();
    std::fs::remove_file(&lock_path).unwrap();
    assert_eq!(acquire(&state).unwrap(), lock_path);
    assert_eq!(held(&state).unwrap(), Some(std::process::id()));
    release(&state).unwrap();
    assert!(names(&state).is_empty());
}
