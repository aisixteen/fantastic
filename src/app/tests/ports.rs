//! EACH FOLDER'S PORT (`src/ports.rs`, included as it is): the app's own pick, kept in its
//! data folder. A remembered port that is free is reused; a taken one rolls to a free one,
//! which is remembered; two folders keep their own ports.

#[path = "../src/ports.rs"]
mod ports;

use std::fs;
use std::net::TcpListener;
use std::path::{Path, PathBuf};

use ports::{pick, remember, remembered, FILE};

const LOOPBACK: &str = "127.0.0.1";

/// A fresh, empty data folder of this test's own, and its ports file.
fn memory(name: &str) -> (PathBuf, PathBuf) {
    let dir =
        std::env::temp_dir().join(format!("fantastic-app-ports-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let file = dir.join(FILE);
    (dir, file)
}

/// A port the OS gives on the loopback, held while the listener lives.
fn held() -> (TcpListener, u16) {
    let l = TcpListener::bind((LOOPBACK, 0)).expect("a port");
    let port = l.local_addr().expect("its address").port();
    (l, port)
}

#[test]
fn a_free_remembered_port_is_reused() {
    let (dir, file) = memory("free");
    let folder = Path::new("/projects/alpha");
    assert_eq!(remembered(&file, folder), None, "nothing kept yet");
    let (l, port) = held();
    remember(&file, folder, port).unwrap();
    drop(l);
    assert_eq!(remembered(&file, folder), Some(port));
    assert_eq!(pick(LOOPBACK, remembered(&file, folder)), Ok(port));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_taken_remembered_port_rolls_and_the_new_one_is_remembered() {
    let (dir, file) = memory("taken");
    let folder = Path::new("/projects/alpha");
    let (taken, port) = held();
    remember(&file, folder, port).unwrap();
    let rolled = pick(LOOPBACK, remembered(&file, folder)).unwrap();
    assert_ne!(rolled, port, "the taken port is not picked");
    assert_ne!(rolled, 0);
    remember(&file, folder, rolled).unwrap();
    assert_eq!(remembered(&file, folder), Some(rolled));
    drop(taken);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn two_folders_keep_separate_ports() {
    let (dir, file) = memory("two");
    let (alpha, beta) = (Path::new("/projects/alpha"), Path::new("/projects/beta"));
    remember(&file, alpha, 41001).unwrap();
    remember(&file, beta, 41002).unwrap();
    assert_eq!(remembered(&file, alpha), Some(41001));
    assert_eq!(remembered(&file, beta), Some(41002));
    remember(&file, alpha, 41003).unwrap();
    assert_eq!(remembered(&file, alpha), Some(41003));
    assert_eq!(
        remembered(&file, beta),
        Some(41002),
        "the other folder's port stays"
    );
    let _ = fs::remove_dir_all(&dir);
}
