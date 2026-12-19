//! THE CANVAS'S OWN URL (#1271): a canvas's record names the web host that serves it
//! (`web_id`, consumer → resource); its URL is that host's, the page of the canvas page the
//! host holds, and `?canvas=<id>`. The canvas ASKS that host (#920): a `reflect`, its own
//! call, settling later; the URL is built from the reply. No record of the host is read.
//!
//! ```text
//!   canvas_root {web_id: web} ──reflect──▶ web: {host, port} ── canvas_page (under web)
//!   http://<host>:<port>/canvas_page/file/index.html?canvas=canvas_root
//! ```
//!
//! The reply's `host` is the address the web host's Host guard answers as (a `--host`
//! address, else loopback); a wildcard there is reached at `localhost`, and an IPv6 literal
//! is bracketed.

use fantastic_host::cps::Done;
use fantastic_host::{find, Host};
use fantastic_kernel::Kernel;
use serde_json::{json, Map, Value};

use crate::By;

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

/// The URL of canvas `canvas` from the `reflect` reply of the web host `web` that serves it:
/// the address that host answers as (`host`) and the port it serves (`port`), on its canvas
/// page `page`. Why there is none, else (no port yet).
pub fn url_from(reply: &Value, web: &str, page: &str, canvas: &str) -> Result<String, String> {
    let port = reply
        .get("port")
        .and_then(Value::as_u64)
        .and_then(|p| u16::try_from(p).ok())
        .filter(|p| *p > 0)
        .ok_or_else(|| format!("the web host `{web}` has no port"))?;
    let host = reply
        .get("host")
        .and_then(Value::as_str)
        .filter(|h| !h.is_empty())
        .ok_or_else(|| format!("the web host `{web}` names no address"))?;
    Ok(page_url(&canvas_authority(host, port), page, canvas))
}

/// THE URL canvas `canvas` reports: the web host its record names and the canvas page that
/// host holds ([`served_by`]), then a `reflect` of that host made as `by` (inside the
/// canvas's handler, the canvas's own call, judged by its own lines). `done` gets the URL
/// built from the reply ([`url_from`]), or why there is none: no host named, no page, the
/// call refused, no port yet. Nothing waits (#920): `done` runs from the reply's settle.
pub async fn url(host: &Host, by: &By, canvas: &str, done: Done<Result<String, String>>) {
    let (web, page) = match served_by(&host.kernel, canvas) {
        Ok(found) => found,
        Err(e) => return done(Err(e)).await,
    };
    let canvas = canvas.to_string();
    let target = web.clone();
    by.own(
        host,
        &target,
        json!({"type": "reflect"}),
        move |out| async move {
            done(match Host::read(out) {
                Ok(reply) => url_from(&reply, &web, &page, &canvas),
                Err(e) => Err(format!("the web host `{web}`: {e}")),
            })
            .await;
        },
    )
    .await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use fantastic_kernel::{Agent, AgentId};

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

    /// A host on a kernel holding the canvas and the web host bundles, its root `kernel`.
    fn world() -> Host {
        let mut k = Kernel::new();
        k.bundles
            .register(crate::HANDLER_MODULE, crate::CanvasBundle);
        k.bundles
            .register(fantastic_web::HANDLER_MODULE, fantastic_web::WebBundle);
        let k = std::sync::Arc::new(k);
        let root = Agent::new(
            AgentId::from("kernel"),
            Some("kernel_state.tools".to_string()),
            None,
            Map::new(),
            std::path::PathBuf::new(),
            false,
        );
        fantastic_kernel::test_support::register(&k, std::sync::Arc::clone(&root));
        k.set_root(root);
        Host {
            kernel: k,
            cfg: fantastic_host::ClientCfg::here(),
            root: "kernel".to_string(),
        }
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

    /// The URL of `canvas` as `by` asks for it.
    async fn url_as(h: &Host, by: &By, canvas: &str) -> Result<String, String> {
        fantastic_host::cps::run(|d| url(h, by, canvas, d)).await
    }

    /// #1271: a canvas's URL is the one of the web host ITS record names, whatever other web
    /// hosts the tree holds, on that host's page; #920: built from that host's `reflect`
    /// reply, the address it answers as and the port it serves.
    #[tokio::test]
    async fn a_canvas_url_is_on_the_web_host_its_record_names() {
        let h = world();
        let k = &h.kernel;
        let web = fantastic_web::HANDLER_MODULE;
        // a first web host by id, with a page of its own: not the one the canvas names
        put(k, "a_web", web, Some("kernel"), json!({"port": 9000}));
        put(k, "a_page", find::PAGE, Some("a_web"), json!({}));
        put(k, "front", web, Some("kernel"), json!({"port": 8123}));
        let board = crate::HANDLER_MODULE;
        put(k, "board", board, Some("kernel"), json!({"main": true}));
        let e = url_as(&h, &By::Operator, "board").await.unwrap_err();
        assert!(e.contains("names no web host"), "{e}");
        set(k, "board", json!({"web_id": "front"}));
        let e = url_as(&h, &By::Operator, "board").await.unwrap_err();
        assert!(e.contains("holds no canvas page"), "{e}");
        put(k, "page2", find::PAGE, Some("front"), json!({}));
        let page = "http://127.0.0.1:8123/page2/file/index.html?canvas=board";
        assert_eq!(
            url_as(&h, &By::Operator, "board").await.as_deref(),
            Ok(page)
        );
        assert_eq!(
            served_by(k, "board"),
            Ok(("front".to_string(), "page2".to_string()))
        );
        // a wildcard listener leaves the host answering as loopback, and the URL names it
        set(k, "front", json!({"bind": "0.0.0.0"}));
        assert_eq!(
            url_as(&h, &By::Operator, "board").await.as_deref(),
            Ok(page)
        );
        // the address the host answers as (a `--host` one); an IPv6 literal bracketed
        set(k, "front", json!({"host": "192.168.1.5"}));
        assert_eq!(
            url_as(&h, &By::Operator, "board").await.as_deref(),
            Ok("http://192.168.1.5:8123/page2/file/index.html?canvas=board")
        );
        set(k, "front", json!({"host": "::1"}));
        assert_eq!(
            url_as(&h, &By::Operator, "board").await.as_deref(),
            Ok("http://[::1]:8123/page2/file/index.html?canvas=board")
        );
        // a host that serves no port yet names no URL
        set(k, "front", json!({"port": 0}));
        let e = url_as(&h, &By::Operator, "board").await.unwrap_err();
        assert!(e.contains("has no port"), "{e}");
        // a host the record names that is not in the tree
        set(k, "board", json!({"web_id": "gone"}));
        let e = url_as(&h, &By::Operator, "board").await.unwrap_err();
        assert!(e.contains("`gone`") && e.contains("not in the tree"), "{e}");
    }

    /// #920: a canvas's `reflect` carries its URL from its own call on its web host: judged
    /// by the canvas's lines, so a canvas holding none on that host reports no URL.
    #[tokio::test]
    async fn a_canvas_reflect_reports_the_url_its_own_call_on_its_web_host_gets() {
        let h = world();
        let k = &h.kernel;
        put(
            k,
            "front",
            fantastic_web::HANDLER_MODULE,
            Some("kernel"),
            json!({"port": 8123}),
        );
        put(k, "page2", find::PAGE, Some("front"), json!({}));
        let board = crate::HANDLER_MODULE;
        put(
            k,
            "lineless",
            board,
            Some("kernel"),
            json!({"web_id": "front"}),
        );
        put(
            k,
            "board",
            board,
            Some("kernel"),
            json!({"web_id": "front", "can": {"front": {"call": ["reflect"]}}}),
        );
        let reflect = |id: &'static str| {
            let h = h.clone();
            async move {
                fantastic_host::cps::op(&h, id, json!({"type": "reflect"}))
                    .await
                    .result
            }
        };
        let r = reflect("board").await;
        assert_eq!(
            r["url"], "http://127.0.0.1:8123/page2/file/index.html?canvas=board",
            "{r}"
        );
        assert_eq!(r["handler_module"], crate::HANDLER_MODULE, "{r}");
        let r = reflect("lineless").await;
        assert!(r.get("error").is_none() && r.get("url").is_none(), "{r}");
        assert_eq!(r["handler_module"], crate::HANDLER_MODULE, "{r}");
    }
}
