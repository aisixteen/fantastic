//! WHICH TOP-LEVEL URLS THE WINDOW MAY SHOW: the app's own origin (the boot
//! page) and the origins of the canvases the app opened. WebKitGTK passes
//! subframe navigations to this filter too, with no frame information, so a
//! frame is admitted by its origin here. Pure.

use tauri::Url;

/// `tauri:` (macOS, Linux), `tauri.localhost` (the app's origin on Windows),
/// and `http` on the origin (scheme, host, port) of one of `canvases`, the
/// canvas URLs the app opened. Anything else is refused.
pub fn allowed(url: &Url, canvases: &[Url]) -> bool {
    match url.scheme() {
        "tauri" => true,
        "http" | "https" if url.host_str() == Some("tauri.localhost") => true,
        "http" => canvases.iter().any(|c| same_origin(c, url)),
        _ => false,
    }
}

fn same_origin(a: &Url, b: &Url) -> bool {
    a.scheme() == b.scheme()
        && a.host_str() == b.host_str()
        && a.port_or_known_default() == b.port_or_known_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(u: &str) -> Url {
        Url::parse(u).expect(u)
    }

    /// Admitted with one canvas opened on 8200.
    fn ok(u: &str) -> bool {
        allowed(
            &url(u),
            &[url(
                "http://127.0.0.1:8200/canvas_page/file/index.html?canvas=canvas_root",
            )],
        )
    }

    #[test]
    fn the_apps_origin_is_admitted_before_any_canvas() {
        assert!(ok("tauri://localhost/index.html"));
        assert!(ok("http://tauri.localhost/index.html"));
        assert!(ok("https://tauri.localhost/"));
        assert!(allowed(&url("tauri://localhost/index.html"), &[]));
        assert!(
            !allowed(&url("http://127.0.0.1:8200/"), &[]),
            "nothing opened yet"
        );
    }

    #[test]
    fn an_opened_canvas_origin_is_admitted() {
        assert!(ok(
            "http://127.0.0.1:8200/canvas_page/file/index.html?canvas=canvas_second"
        ));
        assert!(ok("http://127.0.0.1:8200/"));
        let two = [url("http://127.0.0.1:8200/"), url("http://localhost:8201/")];
        assert!(
            allowed(&url("http://localhost:8201/x"), &two),
            "any opened canvas"
        );
    }

    #[test]
    fn anything_else_is_refused() {
        assert!(!ok("http://127.0.0.1:8300/"), "another port");
        assert!(!ok("http://127.0.0.1/"));
        assert!(
            !ok("http://localhost:8200/"),
            "the canvas port, another host"
        );
        assert!(!ok("https://127.0.0.1:8200/"));
        assert!(!ok("http://127.0.0.2:8200/"));
        assert!(!ok("https://example.com"));
        assert!(!ok("file:///etc/passwd"));
        assert!(!ok("http://tauri.localhost.example.com/"));
    }
}
