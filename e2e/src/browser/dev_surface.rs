//! The DEV SURFACE shared by E55 (an AI builds it) and E56 (a reference one): a tiny
//! project with a build step and a static server, the exec agent that may run exactly
//! those, and the REACTIVE CHECK both score it with 

use crate::cdp::Page;
use regex::Regex;
use serde_json::{json, Map, Value};
use std::path::Path;
use std::time::Duration;

/// The interpreter a test PROGRAM runs under, by absolute path ([`crate::pyexec`] owns it).
///
/// # Panics
/// When there is no python on the `PATH`.
#[must_use]
pub fn py() -> String {
    crate::pyexec::python().expect("a python on the PATH").to_string_lossy().into_owned()
}

/// The build step's program.
pub const BUILD_PY: &str = "import pathlib
title = pathlib.Path(\"app/title.txt\").read_text()
pathlib.Path(\"dist\").mkdir(exist_ok=True)
pathlib.Path(\"dist/index.html\").write_text(f'<h1 id=\"t\">{title}</h1>')
print(f\"built: {title}\", flush=True)
";

/// The static server: `dist` on loopback. Not `-m http.server`: its bind reverse-resolves
/// the address (`socket.getfqdn`) before it says it listens, and a CI resolver stalled
/// that past the check's wait (macOS runners).
pub const SERVE_PY: &str = "import functools, http.server, socketserver, sys
class Server(http.server.ThreadingHTTPServer):
    def server_bind(self):
        socketserver.TCPServer.server_bind(self)
        self.server_name, self.server_port = \"127.0.0.1\", self.server_address[1]
port = int(sys.argv[1])
handler = functools.partial(http.server.SimpleHTTPRequestHandler, directory=\"dist\")
with Server((\"127.0.0.1\", port), handler) as httpd:
    print(f\"Serving HTTP on 127.0.0.1 port {port}\", flush=True)
    httpd.serve_forever()
";

/// The build step: `PY build.py`.
#[must_use]
pub fn build_argv() -> Vec<String> {
    vec![py(), "build.py".into()]
}

/// The static server on `port`, serving `dist` on loopback — its "Serving HTTP" line
/// reaches the run log the moment it listens.
#[must_use]
pub fn run_argv(port: u16) -> Vec<String> {
    vec![py(), "-u".into(), "serve.py".into(), port.to_string()]
}

/// `shlex.join`: each word quoted when it holds anything outside `[A-Za-z0-9@%+=:,./-]`.
#[must_use]
pub fn shlex_join(argv: &[String]) -> String {
    argv.iter()
        .map(|a| {
            if !a.is_empty() && a.chars().all(|c| c.is_ascii_alphanumeric() || "@%+=:,./-_".contains(c)) {
                a.clone()
            } else {
                format!("'{}'", a.replace('\'', "'\"'\"'"))
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Python's `re.escape` (3.7+): only the characters a regex can read as special are backslashed.
#[must_use]
pub fn re_escape(s: &str) -> String {
    s.chars().map(|c| if "()[]{}?*+-|^$\\.&~# \t\n\r\x0b\x0c".contains(c) { format!("\\{c}") } else { c.to_string() }).collect()
}

/// The project: `app/title.txt`, `build.py`, `serve.py`.
///
/// # Errors
/// A file cannot be written.
pub fn write_project(proj: &Path, title: &str) -> std::io::Result<()> {
    std::fs::create_dir_all(proj.join("app"))?;
    std::fs::write(proj.join("app").join("title.txt"), title)?;
    std::fs::write(proj.join("build.py"), BUILD_PY)?;
    std::fs::write(proj.join("serve.py"), SERVE_PY)
}

/// `dev`: exactly the build step and the static server on `port`.
#[must_use]
pub fn exec_record(port: u16) -> Value {
    let allowed: Vec<String> = [build_argv(), run_argv(port)].iter().map(|a| format!("^{}$", re_escape(&shlex_join(a)))).collect();
    json!({"id": "dev", "handler_module": "exec_bridge.tools", "parent_id": "canvas_root", "allowed": allowed, "cwd": ".", "inherit_env": ["*"]})
}

// A PANEL is an agent's renderer, drawn in the shadow root of its frame's body (one page,
// no iframes of the canvas's own). A renderer may still embed an `<iframe src>` (a dev
// server's app, a PDF): those are read through CDP, as frames.
/// Every child FRAME of the page (an `<iframe>` a renderer embeds) — the canvas page itself
/// (the top frame) is left out. Each is its `frame` object.
///
/// # Errors
/// As [`Page::cdp`].
pub async fn frames(pg: &Page) -> crate::Result<Vec<Value>> {
    fn walk(n: &Value, top: bool, out: &mut Vec<Value>) {
        if !top {
            out.push(n.get("frame").cloned().unwrap_or_else(|| json!({})));
        }
        for c in n["childFrames"].as_array().into_iter().flatten() {
            walk(c, false, out);
        }
    }
    let tree = pg.cdp("Page.getFrameTree", json!({})).await?;
    let mut out = Vec::new();
    walk(&tree["frameTree"], true, &mut out);
    Ok(out)
}

/// `expr` in every OUT-OF-PROCESS frame: an embedded page of another origin (a dev server
/// on its own port) runs in its own process, absent from the page's frame tree.
async fn oopif_eval(pg: &Page, expr: &str, url_has: Option<&str>) -> crate::Result<Vec<Value>> {
    let mut vals = Vec::new();
    let t = Duration::from_secs(15);
    let targets = pg.call("Target.getTargets", json!({}), None, t).await?;
    for ti in targets["targetInfos"].as_array().into_iter().flatten() {
        if ti["type"] != "iframe" || url_has.is_some_and(|u| !ti["url"].as_str().unwrap_or("").contains(u)) {
            continue;
        }
        let one = async {
            let a = pg.call("Target.attachToTarget", json!({"targetId": ti["targetId"], "flatten": true}), None, t).await?;
            let sid = a["sessionId"].as_str().ok_or("no session")?.to_string();
            let r = pg.call("Runtime.evaluate", json!({"expression": expr, "returnByValue": true}), Some(&sid), t).await?;
            crate::Result::Ok(r["result"]["value"].clone())
        };
        if let Ok(v) = one.await {
            vals.push(v);
        }
    }
    Ok(vals)
}

/// JS: `expr` evaluated against every renderer's shadow root, in page order: `document` in
/// `expr` is that root (its `body` the renderer's `.view`, else the frame body), so one
/// expression reads a renderer and an embedded page alike. A throw is `null`.
#[must_use]
pub fn shadow_each(expr: &str) -> String {
    format!(
        "(()=>{{const out=[]; for(const b of [...document.querySelectorAll('.agent-frame .frame-body')]){{const r=b.shadowRoot; if(!r) continue; const doc=new Proxy(r,{{get(t,k){{if(k==='body') return t.querySelector('.view')||t.host; const v=Reflect.get(t,k,t); return typeof v==='function'?v.bind(t):v;}}}}); try{{out.push(((document)=>({expr}))(doc));}}catch(e){{out.push(null);}}}} return out;}})()"
    )
}

/// `expr` evaluated in every PANEL: each renderer's shadow root ([`shadow_each`]; only when
/// `url_has` is `None`), then every (matching) embedded frame — in-process frames in an
/// isolated world, out-of-process ones through their own target session.
///
/// # Errors
/// As [`Page::cdp`] for the page, the frame tree and the target list.
pub async fn frame_eval(pg: &Page, expr: &str, url_has: Option<&str>) -> crate::Result<Vec<Value>> {
    let mut vals = Vec::new();
    if url_has.is_none() {
        vals.extend(pg.js(&shadow_each(expr)).await?.as_array().cloned().unwrap_or_default());
    }
    vals.extend(oopif_eval(pg, expr, url_has).await?);
    for fr in frames(pg).await? {
        if url_has.is_some_and(|u| !fr["url"].as_str().unwrap_or("").contains(u)) {
            continue;
        }
        let one = async {
            let w = pg.cdp("Page.createIsolatedWorld", json!({"frameId": fr["id"], "worldName": "probe"})).await?;
            let r = pg.cdp("Runtime.evaluate", json!({"expression": expr, "contextId": w["executionContextId"], "returnByValue": true})).await?;
            crate::Result::Ok(r["result"]["value"].clone())
        };
        if let Ok(v) = one.await {
            vals.push(v);
        }
    }
    Ok(vals)
}

/// Click the first button whose text (leading icons such as ▶ ignored) starts with
/// `label`, in any panel. A panel the AI just placed or updated may be redrawing: the
/// button is waited for (up to `secs`), then clicked once.
///
/// # Errors
/// As [`Page::cdp`].
pub async fn click_button(pg: &Page, label: &str, secs: f64) -> crate::Result<bool> {
    let expr = format!(
        "(()=>{{const b=[...document.querySelectorAll('button')].find(b=>b.textContent.replace(/^[^\\p{{L}}\\p{{N}}]+/u,'').toLowerCase().startsWith({}));if(b){{b.click();return true}}return false}})()",
        serde_json::to_string(&label.to_lowercase())?
    );
    for _ in 0..((secs * 2.0) as u64) {
        if frame_eval(pg, &expr, None).await?.iter().any(crate::value::truthy) {
            return Ok(true);
        }
        // NO EVENT: the button appears in a panel frame with no event to the run
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    Ok(false)
}

/// Every panel's text (renderers and embedded frames), joined by newlines.
///
/// # Errors
/// As [`frame_eval`].
pub async fn texts(pg: &Page) -> crate::Result<String> {
    let v = frame_eval(pg, "document.body ? document.body.innerText : ''", None).await?;
    Ok(v.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("\n"))
}

/// Every embedded frame's url.
///
/// # Errors
/// As [`frames`].
pub async fn frame_urls(pg: &Page) -> crate::Result<Vec<String>> {
    Ok(frames(pg).await?.iter().map(|f| f["url"].as_str().unwrap_or("").to_string()).collect())
}

/// The running app's text, from whatever frame loads it.
///
/// # Errors
/// As [`frame_eval`].
pub async fn app_text(pg: &Page, port: u16) -> crate::Result<String> {
    let v = frame_eval(pg, "document.body ? document.body.innerText : ''", Some(&format!(":{port}"))).await?;
    Ok(v.iter().filter_map(Value::as_str).collect())
}

async fn has(pg: &Page, pat: &str) -> crate::Result<bool> {
    Ok(Regex::new(pat)?.is_match(&texts(pg).await?))
}

async fn app_shows(pg: &Page, port: u16, want: &str) -> crate::Result<bool> {
    Ok(app_text(pg, port).await?.contains(want))
}

/// Poll `pred` every half second, at most `secs`.
async fn until_true<F, Fut>(secs: f64, mut pred: F) -> crate::Result<bool>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = crate::Result<bool>>,
{
    for _ in 0..((secs * 2.0) as u64) {
        if pred().await? {
            return Ok(true);
        }
        // NO EVENT: `pred` reads a page or an app with no push to the run
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    Ok(false)
}

/// Build → Run → Stop → edit + Build + Run, each observed on the page. RAPID: a check
/// whose click found no button fails at once — nothing waits on an effect whose cause
/// never happened; a check that passes returns on its first hit.
///
/// # Errors
/// As [`Page::cdp`].
pub async fn reactive_check(pg: &Page, proj: &Path, port: u16) -> crate::Result<Map<String, Value>> {
    let mut r = Map::new();
    let set = |r: &mut Map<String, Value>, k: &str, v: bool| {
        r.insert(k.to_string(), Value::Bool(v));
    };
    let get = |r: &Map<String, Value>, k: &str| r.get(k).and_then(Value::as_bool).unwrap_or(false);

    let c = click_button(pg, "build", 8.0).await?;
    set(&mut r, "build_clicked", c);
    let v = get(&r, "build_clicked") && until_true(20.0, || has(pg, "built: Hello v1")).await?;
    set(&mut r, "build_logged", v);
    let c = click_button(pg, "run", 8.0).await?;
    set(&mut r, "run_clicked", c);
    let v = get(&r, "run_clicked") && until_true(20.0, || has(pg, r"(?i)\brunning\b")).await?;
    set(&mut r, "run_status", v);
    let v = get(&r, "run_clicked") && until_true(25.0, || app_shows(pg, port, "Hello v1")).await?;
    set(&mut r, "app_shown", v);
    if get(&r, "run_clicked") && !get(&r, "app_shown") {
        // what the page holds instead: every frame's url, the app frame's src, the run log
        let diag = json!({
            "frames": frames(pg).await?.iter().map(|f| f["url"].clone()).collect::<Vec<_>>(),
            "app_src": pg.js("[...document.querySelectorAll('.agent-frame .frame-body')].flatMap(b=>[...(b.shadowRoot?b.shadowRoot.querySelectorAll('iframe'):[])]).map(f=>f.src)").await?,
            "text": app_text(pg, port).await?,
            "runlog": frame_eval(pg, "document.getElementById('l')?.textContent || null", None).await?.into_iter().filter(crate::value::truthy).take(4).collect::<Vec<_>>(),
        });
        println!("app diag: {}", diag.to_string().chars().take(2000).collect::<String>());
    }
    let c = click_button(pg, "stop", 8.0).await?;
    set(&mut r, "stop_clicked", c);
    let v = get(&r, "stop_clicked") && until_true(20.0, || has(pg, r"(?i)\bstopped\b|\bexited\b|\bdone\b")).await?;
    set(&mut r, "stop_status", v);
    std::fs::write(proj.join("app").join("title.txt"), "Hello v2")?;
    let rebuild = click_button(pg, "build", 8.0).await?;
    let v = rebuild && until_true(20.0, || has(pg, "built: Hello v2")).await?;
    set(&mut r, "rebuilt", v);
    let rerun = click_button(pg, "run", 8.0).await?;
    let v = rerun && until_true(25.0, || app_shows(pg, port, "Hello v2")).await?;
    set(&mut r, "app_changed", v);
    click_button(pg, "stop", 8.0).await?;
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_exec_record_allows_exactly_the_two_steps() {
        let r = exec_record(4321);
        let allowed = r["allowed"].as_array().unwrap();
        assert_eq!(allowed.len(), 2);
        let (b, s) = (allowed[0].as_str().unwrap(), allowed[1].as_str().unwrap());
        assert!(b.starts_with('^') && b.ends_with("build\\.py$"), "{b}");
        assert!(s.ends_with("serve\\.py 4321$") || s.contains("serve\\.py\\ 4321"), "{s}");
        let re = Regex::new(b).unwrap();
        assert!(re.is_match(&shlex_join(&build_argv())));
        assert!(!re.is_match("rm -rf /"));
    }

    #[test]
    fn shlex_quotes_what_python_quotes() {
        assert_eq!(shlex_join(&["a".into(), "b c".into(), "it's".into(), String::new()]), "a 'b c' 'it'\"'\"'s' ''");
        assert_eq!(re_escape("a b.c_"), "a\\ b\\.c_");
    }

    #[test]
    fn a_shadow_eval_binds_document_to_each_root() {
        let js = shadow_each("document.body.innerText");
        assert!(js.contains("b.shadowRoot") && js.contains("((document)=>(document.body.innerText))(doc)"), "{js}");
        assert!(js.contains("t.querySelector('.view')||t.host"), "{js}");
    }

    #[test]
    fn the_project_has_its_three_files() {
        let d = crate::oslayer::mkdtemp("e2e-unit-dev-").unwrap();
        write_project(&d, "Hello v1").unwrap();
        assert_eq!(std::fs::read_to_string(d.join("app/title.txt")).unwrap(), "Hello v1");
        assert!(std::fs::read_to_string(d.join("build.py")).unwrap().starts_with("import pathlib\n"));
        assert!(std::fs::read_to_string(d.join("serve.py")).unwrap().contains("serve_forever()"));
        let _ = std::fs::remove_dir_all(d);
    }
}
