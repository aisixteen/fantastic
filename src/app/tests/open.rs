//! WHAT THE WINDOW OPENS (`src/open.rs`, included as it is): a folder's paths, the URL its
//! canvas reports opened only on this machine's loopback, a URL as it is, and a target that
//! is not a folder refused by name.

#[path = "../src/open.rs"]
#[allow(dead_code)]
mod open;

use std::fs;
use std::path::PathBuf;

use open::{canvas_url, folder_of, url_target};

/// A fresh, empty folder of this test's own.
fn folder(name: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("fantastic-app-open-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("a test folder");
    dir
}

#[test]
fn the_url_the_canvas_reports_on_the_loopback_opens_as_it_is() {
    let page = "/canvas_page/file/index.html?canvas=canvas_root";
    for authority in ["127.0.0.1:8123", "localhost:8088", "[::1]:8088"] {
        let url = format!("http://{authority}{page}");
        assert_eq!(canvas_url(&url), Ok(url.clone()));
    }
}

#[test]
fn a_canvas_url_on_a_wildcard_or_off_the_loopback_is_refused() {
    let page = "/canvas_page/file/index.html?canvas=canvas_root";
    for (authority, host) in [("0.0.0.0:8088", "0.0.0.0"), ("[::]:8088", "::")] {
        let url = format!("http://{authority}{page}");
        assert_eq!(
            canvas_url(&url),
            Err(format!("the canvas's URL {url} names {host}, every interface, not only this machine's loopback")),
            "a wildcard names every interface"
        );
    }
    let url = format!("http://192.168.1.5:8088{page}");
    assert_eq!(
        canvas_url(&url),
        Err(format!(
            "the canvas's URL {url} names 192.168.1.5, not this machine's loopback"
        ))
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
