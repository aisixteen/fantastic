//! THE CANVAS'S OWN URL (#1271): a canvas's record names the web host that serves it
//! (`web_id`, consumer → resource); its URL is that host's, the page of the canvas page the
//! host holds, and `?canvas=<id>`.
//!
//! ```text
//!   canvas_root {web_id: web} ──▶ web {port, bind|host} ──▶ canvas_page (under web)
//!   http://<the address web listens on>:<port>/canvas_page/file/index.html?canvas=canvas_root
//! ```
//!
//! A wildcard listener (`0.0.0.0`, `::`) is reached at `localhost`, which the web host's
//! Host guard admits on its loopback identity; an IPv6 literal is bracketed.

use fantastic_host::find;
use fantastic_kernel::Kernel;
use serde_json::{Map, Value};

/// The record field naming the web host a canvas is served by (an agent id).
pub const WEB_FIELD: &str = "web_id";

/// The page of canvas `canvas` at `authority`, served by the canvas page `page`: one canvas
/// per tab, by `?canvas` (the page has no default: the URL names it).
#[must_use]
pub fn page_url(authority: &str, page: &str, canvas: &str) -> String {
    format!("http://{authority}/{page}/file/index.html?canvas={canvas}")
}

/// A wildcard listener address (`0.0.0.0`, `::`): it listens on every address, and a
/// browser cannot dial it.
#[must_use]
pub fn is_wildcard(host: &str) -> bool {
    matches!(host, "0.0.0.0" | "::")
}

/// The authority a browser dials for a web host listening at `host` on `port`. A wildcard
/// is reached at `localhost`, which the Host guard admits on the loopback identity
/// (`fantastic_web`'s `origin.rs`); an IPv6 literal is bracketed, as a URL spells it;
/// any other address is itself.
#[must_use]
pub fn canvas_authority(host: &str, port: u16) -> String {
    match host {
        h if is_wildcard(h) => format!("localhost:{port}"),
        h if h.contains(':') => format!("[{h}]:{port}"),
        h => format!("{h}:{port}"),
    }
}

fn meta(kernel: &Kernel, id: &str) -> Option<Map<String, Value>> {
    kernel.resolve_target(id).map(|a| a.record().meta.clone())
}

/// The web host canvas `canvas` names (`web_id`), or why it names none in the tree.
pub fn web_of(kernel: &Kernel, canvas: &str) -> Result<String, String> {
    let rec = meta(kernel, canvas).ok_or_else(|| format!("no canvas `{canvas}` in the tree"))?;
    let web = rec
        .get(WEB_FIELD)
        .and_then(Value::as_str)
        .filter(|w| !w.is_empty())
        .ok_or_else(|| format!("the canvas `{canvas}` names no web host (`{WEB_FIELD}`)"))?
        .to_string();
    if !kernel.exists(&web) {
        return Err(format!(
            "the web host `{web}` that the canvas `{canvas}` names is not in the tree"
        ));
    }
    Ok(web)
}

/// The web host canvas `canvas` names ([`web_of`]) and the canvas page that host holds:
/// `(web, page)`, or why one is missing.
pub fn served_by(kernel: &Kernel, canvas: &str) -> Result<(String, String), String> {
    let web = web_of(kernel, canvas)?;
    let page = find::under(kernel, &web, find::PAGE)
        .into_iter()
        .next()
        .ok_or_else(|| {
            format!(
                "the web host `{web}` holds no canvas page (`{}`)",
                find::PAGE
            )
        })?;
    Ok((web, page))
}

/// THE URL canvas `canvas` reports: the web host its record names, on the address that
/// host listens on and the port its record holds, the page of its canvas page, and
/// `?canvas=<canvas>`. Why it has none, else (no host named, no page, no port yet).
pub fn url_of(kernel: &Kernel, canvas: &str) -> Result<String, String> {
    let (web, page) = served_by(kernel, canvas)?;
    let rec = meta(kernel, &web).unwrap_or_default();
    let port = rec
        .get("port")
        .and_then(Value::as_u64)
        .and_then(|p| u16::try_from(p).ok())
        .filter(|p| *p > 0)
        .ok_or_else(|| format!("the web host `{web}` has no port"))?;
    Ok(page_url(
        &canvas_authority(&fantastic_web::listen_host(&rec), port),
        &page,
        canvas,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use fantastic_kernel::{Agent, AgentId};
    use serde_json::json;

    #[test]
    fn the_page_url_opens_one_canvas_by_its_query() {
        assert_eq!(
            page_url("127.0.0.1:8123", "canvas_page", "canvas_root"),
            "http://127.0.0.1:8123/canvas_page/file/index.html?canvas=canvas_root"
        );
        assert_eq!(
            page_url("localhost:8088", "canvas_page", "canvas_garage"),
            "http://localhost:8088/canvas_page/file/index.html?canvas=canvas_garage"
        );
    }

    #[test]
    fn a_wildcard_bind_is_reached_at_localhost_and_other_addresses_are_themselves() {
        // a browser cannot dial a wildcard: the guard admits `localhost` for it
        assert_eq!(canvas_authority("0.0.0.0", 8088), "localhost:8088");
        assert_eq!(canvas_authority("::", 8088), "localhost:8088");
        // a loopback bind keeps the address it names
        assert_eq!(canvas_authority("127.0.0.1", 8123), "127.0.0.1:8123");
        assert_eq!(canvas_authority("localhost", 8123), "localhost:8123");
        // a LAN address answers itself; an IPv6 literal is bracketed as a URL spells it
        assert_eq!(canvas_authority("192.168.1.5", 8088), "192.168.1.5:8088");
        assert_eq!(canvas_authority("::1", 8088), "[::1]:8088");
    }

    /// Put a record of bundle `hm` in the tree under `parent`, unbooted (no listener runs).
    fn put(k: &Kernel, id: &str, hm: &str, parent: Option<&str>, meta: Value) {
        fantastic_kernel::test_support::register(
            k,
            Agent::new(
                AgentId::from(id),
                Some(hm.to_string()),
                parent.map(AgentId::from),
                meta.as_object().cloned().unwrap_or_default(),
                std::path::PathBuf::new(),
                false,
            ),
        );
    }

    /// Set `patch` on `id`'s record.
    fn set(k: &Kernel, id: &str, patch: Value) {
        fantastic_kernel::test_support::update(
            k,
            &AgentId::from(id),
            patch.as_object().cloned().unwrap_or_default(),
        );
    }

    /// #1271: a canvas's URL is the one of the web host ITS record names, whatever other web
    /// hosts the tree holds, on that host's page and the address it listens on.
    #[test]
    fn a_canvas_url_is_on_the_web_host_its_record_names() {
        let k = Kernel::new();
        put(&k, "kernel", "kernel_state.tools", None, json!({}));
        // a first web host by id, with a page of its own: not the one the canvas names
        put(
            &k,
            "a_web",
            find::WEB,
            Some("kernel"),
            json!({"port": 9000}),
        );
        put(&k, "a_page", find::PAGE, Some("a_web"), json!({}));
        put(
            &k,
            "front",
            find::WEB,
            Some("kernel"),
            json!({"port": 8123}),
        );
        let board = crate::HANDLER_MODULE;
        put(&k, "board", board, Some("kernel"), json!({"main": true}));
        let e = url_of(&k, "board").unwrap_err();
        assert!(e.contains("names no web host"), "{e}");
        set(&k, "board", json!({"web_id": "front"}));
        let e = url_of(&k, "board").unwrap_err();
        assert!(e.contains("holds no canvas page"), "{e}");
        put(&k, "page2", find::PAGE, Some("front"), json!({}));
        assert_eq!(
            url_of(&k, "board").as_deref(),
            Ok("http://127.0.0.1:8123/page2/file/index.html?canvas=board")
        );
        assert_eq!(
            served_by(&k, "board"),
            Ok(("front".to_string(), "page2".to_string()))
        );
        // the address the host listens on: its `bind`, a wildcard reached at localhost
        set(&k, "front", json!({"bind": "0.0.0.0"}));
        assert_eq!(
            url_of(&k, "board").as_deref(),
            Ok("http://localhost:8123/page2/file/index.html?canvas=board")
        );
        // a host whose record holds no port yet names no URL
        set(&k, "front", json!({"port": 0}));
        let e = url_of(&k, "board").unwrap_err();
        assert!(e.contains("has no port"), "{e}");
        // a host the record names that is not in the tree
        set(&k, "board", json!({"web_id": "gone"}));
        let e = url_of(&k, "board").unwrap_err();
        assert!(e.contains("`gone`") && e.contains("not in the tree"), "{e}");
    }
}
