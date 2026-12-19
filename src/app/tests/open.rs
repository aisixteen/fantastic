//! WHAT THE WINDOW OPENS (`src/open.rs`, included as it is): a folder's paths and
//! the canvas URL its `web` record names, the run file the app writes while it
//! serves, a URL as it is, and a target that is not a folder refused by name.

#[path = "../src/open.rs"]
#[allow(dead_code)]
mod open;

use std::fs;
use std::path::PathBuf;

use fantastic_home::CanvasRun;
use open::{canvas_url, folder_of, run_file, run_text, url_target};
use serde_json::{json, Map, Value};

/// A fresh, empty folder of this test's own.
fn folder(name: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("fantastic-app-open-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("a test folder");
    dir
}

fn web(v: Value) -> Map<String, Value> {
    v.as_object().expect("an object").clone()
}

/// The URL of the blueprint's main canvas on its page (the ids its root names).
fn canvas_url_of(web: &Map<String, Value>) -> Result<(String, u16), String> {
    canvas_url(web, "canvas_page", "canvas_root")
}

#[test]
fn the_web_record_names_the_main_canvas_url() {
    let page = "/canvas_page/file/index.html?canvas=canvas_root";
    assert_eq!(
        canvas_url_of(&web(json!({"port": 8123}))),
        Ok((format!("http://127.0.0.1:8123{page}"), 8123)),
        "no host: loopback"
    );
    assert_eq!(
        canvas_url_of(&web(json!({"port": 8088, "bind": "::1"}))),
        Ok((format!("http://[::1]:8088{page}"), 8088)),
        "an IPv6 literal is bracketed"
    );
    // the page and the canvas are the ones named (the root's ids), not fixed
    assert_eq!(
        canvas_url(&web(json!({"port": 8123})), "page2", "canvas_two"),
        Ok((
            "http://127.0.0.1:8123/page2/file/index.html?canvas=canvas_two".to_string(),
            8123
        ))
    );
}

#[test]
fn a_web_record_with_no_port_or_off_loopback_is_refused() {
    assert_eq!(
        canvas_url_of(&web(json!({}))),
        Err("the `web` record has no port".into())
    );
    assert_eq!(
        canvas_url_of(&web(json!({"port": 0}))),
        Err("the `web` record has no port".into())
    );
    for any in ["0.0.0.0", "::"] {
        assert_eq!(
            canvas_url_of(&web(json!({"port": 8088, "bind": any}))),
            Err(format!("the folder's `web` listens on {any}, every interface, not only this machine's loopback")),
            "a wildcard listens off the loopback too"
        );
    }
    assert_eq!(
        canvas_url_of(&web(json!({"port": 8088, "bind": "192.168.1.5"}))),
        Err("the folder's `web` listens on 192.168.1.5, not on this machine's loopback".into())
    );
}

#[test]
fn the_run_file_is_in_the_state_folder_and_reads_back() {
    let dir = folder("run");
    let file = run_file(&dir);
    assert!(
        file.ends_with(".fantastic/cli/canvas.yaml"),
        "{}",
        file.display()
    );
    let url = "http://127.0.0.1:8123/canvas_page/file/index.html?canvas=canvas_root";
    let run = CanvasRun::parse(&run_text(4242, 8123, url)).expect("a run file");
    assert_eq!(
        (run.pid, run.port, run.canvas.url.as_str()),
        (4242, 8123, url)
    );
    let _ = fs::remove_dir_all(&dir);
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
