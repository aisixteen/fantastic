//! `--headless` SAYS WHERE ITS PAGE IS (#1296): through the real binary, a fresh folder started
//! with `--headless` (no `canvas` recipe) prints `fantastic: the canvas: <url>` on stdout at
//! start, as `canvas` does, and that URL answers 200 with the page.
#![cfg(unix)]

use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_fantastic")
}

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("fc-headless-url-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// The URL an announce line names, or `None` for any other line.
fn announced(line: &str) -> Option<&str> {
    line.strip_prefix("fantastic: the canvas: ").map(str::trim)
}

/// `http://HOST:PORT/PATH` split into `HOST:PORT` and `/PATH` (query included).
fn split(url: &str) -> Option<(&str, &str)> {
    let rest = url.strip_prefix("http://")?;
    let at = rest.find('/').unwrap_or(rest.len());
    let (addr, path) = rest.split_at(at);
    Some((addr, if path.is_empty() { "/" } else { path }))
}

/// One HTTP/1.0 GET: the status code and the body.
fn get(url: &str) -> (u16, String) {
    let (addr, path) = split(url).unwrap_or_else(|| panic!("not an http URL: {url}"));
    let mut s = std::net::TcpStream::connect(addr).unwrap_or_else(|e| panic!("{addr}: {e}"));
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    write!(s, "GET {path} HTTP/1.0\r\nHost: {addr}\r\n\r\n").unwrap();
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    let status = out
        .split_whitespace()
        .nth(1)
        .and_then(|c| c.parse().ok())
        .unwrap_or(0);
    let body = out
        .split_once("\r\n\r\n")
        .map_or("", |(_, b)| b)
        .to_string();
    (status, body)
}

#[test]
fn the_url_headless_prints_answers_200() {
    let t = scratch("printed");
    let (work, home) = (t.join("w"), t.join("home"));
    for d in [&work, &home] {
        std::fs::create_dir_all(d).unwrap();
    }
    let mut host = Command::new(bin())
        .arg("--headless")
        .current_dir(&work)
        .env("FANTASTIC_HOME", &home)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("the host starts");

    // the announce line, read off stdout among the message stream
    let (tx, rx) = std::sync::mpsc::channel();
    let out = host.stdout.take().expect("stdout piped");
    std::thread::spawn(move || {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            if let Some(url) = announced(&line) {
                let _ = tx.send(url.to_string());
                return;
            }
        }
    });
    let url = rx.recv_timeout(Duration::from_secs(60));

    let page = url.as_ref().ok().map(|u| get(u));

    let _ = Command::new("kill").arg(host.id().to_string()).status();
    let end = Instant::now() + Duration::from_secs(30);
    while host.try_wait().unwrap().is_none() {
        if Instant::now() > end {
            let _ = host.kill();
            panic!("the host did not stop on SIGTERM");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let _ = std::fs::remove_dir_all(&t);

    let url = url.expect("`--headless` printed `fantastic: the canvas: <url>` within 60 s");
    assert!(
        url.contains("/canvas_page/") && url.contains("canvas="),
        "the URL names the canvas page and its canvas: {url}"
    );
    let (status, body) = page.expect("fetched");
    assert_eq!(status, 200, "{url}: {body}");
    assert!(body.to_lowercase().contains("<html"), "{url}: {body}");
}

#[test]
fn an_announce_line_names_its_url_and_splits() {
    assert_eq!(
        announced(
            "fantastic: the canvas: http://127.0.0.1:5/canvas_page/file/index.html?canvas=c \n"
        ),
        Some("http://127.0.0.1:5/canvas_page/file/index.html?canvas=c")
    );
    assert_eq!(announced("[3] web call boot"), None);
    assert_eq!(
        split("http://127.0.0.1:5/a?b=c"),
        Some(("127.0.0.1:5", "/a?b=c"))
    );
    assert_eq!(split("http://127.0.0.1:5"), Some(("127.0.0.1:5", "/")));
    assert_eq!(split("https://x/"), None);
}
