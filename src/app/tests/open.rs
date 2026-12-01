//! WHAT THE WINDOW OPENS (`src/open.rs`, included as it is): a folder's running
//! canvas from its run file, a URL as it is, and a folder with nothing running
//! refused by name.

#[path = "../src/open.rs"]
#[allow(dead_code)]
mod open;

use std::fs;
use std::path::PathBuf;

use open::{run_file, url_of, Target};

/// A fresh, empty folder of this test's own.
fn folder(name: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("fantastic-app-open-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("a test folder");
    dir
}

#[test]
fn a_folder_with_a_run_file_opens_its_url() {
    let dir = folder("running");
    let url = "http://127.0.0.1:8123/canvas_page/file/index.html?canvas=canvas_root";
    let file = run_file(&dir);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, format!("pid: 4242\nport: 8123\nurl: {url}\n")).unwrap();
    assert!(
        file.ends_with(".fantastic/cli/canvas.yaml"),
        "{}",
        file.display()
    );
    assert_eq!(url_of(&Target::Folder(dir.clone())), Ok(url.to_string()));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_url_argument_opens_as_is() {
    for url in [
        "http://127.0.0.1:8200/canvas_page/file/index.html?canvas=canvas_second",
        "http://localhost:8200/",
        "http://[::1]:8200/canvas_page/file/index.html",
    ] {
        assert_eq!(url_of(&Target::Url(url.into())), Ok(url.to_string()));
    }
    for url in [
        "https://example.com/",
        "http://127.0.0.1/",
        "http://10.0.0.2:8200/",
    ] {
        let e = url_of(&Target::Url(url.into())).expect_err(url);
        assert_eq!(e, format!("{url} is not a canvas on this machine"));
    }
}

#[test]
fn a_folder_with_nothing_running_says_so() {
    let dir = folder("idle");
    let said = format!(
        "No canvas is running in {}. Start one there with `fantastic`, then open the folder again.",
        dir.display()
    );
    assert_eq!(
        url_of(&Target::Folder(dir.clone())),
        Err(said.clone()),
        "no run file"
    );
    let file = run_file(&dir);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, "pid: 1\n").unwrap();
    assert_eq!(
        url_of(&Target::Folder(dir.clone())),
        Err(said),
        "not a run file"
    );
    let _ = fs::remove_dir_all(&dir);
}
