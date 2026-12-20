//! WHAT THE WINDOW OPENS (`src/open.rs`, included as it is): a folder's paths, its canvas's
//! page on the loopback port the app picked, a URL as it is, and a target that is not a
//! folder refused by name.

#[path = "../src/open.rs"]
#[allow(dead_code)]
mod open;

use std::fs;
use std::path::PathBuf;

use open::{canvas_page, folder_of, url_target};

/// A fresh, empty folder of this test's own.
fn folder(name: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("fantastic-app-open-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("a test folder");
    dir
}

#[test]
fn a_folders_canvas_opens_on_the_loopback_at_the_port_the_app_picked() {
    assert_eq!(
        canvas_page(54321, "canvas_page", "canvas_root"),
        "http://127.0.0.1:54321/canvas_page/file/index.html?canvas=canvas_root"
    );
    assert_eq!(
        canvas_page(8200, "page2", "canvas_two"),
        "http://127.0.0.1:8200/page2/file/index.html?canvas=canvas_two"
    );
}

#[test]
fn a_url_argument_opens_as_is() {
    for url in [
        "http://127.0.0.1:8200/canvas_page/file/index.html?canvas=canvas_second",
        "http://localhost:8200/",
        "http://[::1]:8200/canvas_page/file/index.html",
    ] {
        assert_eq!(url_target(url), Ok(url.to_string()));
    }
    for url in [
        "https://example.com/",
        "http://127.0.0.1/",
        "http://10.0.0.2:8200/",
    ] {
        let e = url_target(url).expect_err(url);
        assert_eq!(e, format!("{url} is not a canvas on this machine"));
    }
}

#[test]
fn a_target_that_is_not_a_folder_says_so() {
    let dir = folder("target");
    assert_eq!(folder_of(&dir), Ok(dir.clone()));
    let file = dir.join("notes.txt");
    fs::write(&file, "x").unwrap();
    assert_eq!(
        folder_of(&file),
        Err(format!("{} is not a folder", file.display()))
    );
    let none = dir.join("absent");
    assert_eq!(
        folder_of(&none),
        Err(format!("{} is not a folder", none.display()))
    );
    let _ = fs::remove_dir_all(&dir);
}
