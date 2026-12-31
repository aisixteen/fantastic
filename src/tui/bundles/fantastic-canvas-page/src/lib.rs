//! THE CANVAS PAGE, as an ordinary bundle built outside the kernel tree.
//!
//! A `canvas_page` agent is a child of a `web` host.
//! It serves the canvas app from the binary itself: the page's plain-JS module files
//! (embedded byte-for-byte by `build.rs`; `client/index.js` is the base thin client a
//! product page imports, `vendor/` holds three, xterm and KaTeX), plus an `index.html` whose
//! import map names the vendored libraries and whose one module script is `client/boot.js`. The
//! host's generic `GET /<id>/file/<path>` route pipes them, because this agent
//! answers the SOURCE verb `read_stream` and declares it on its record (`verbs`).
//! Read-only: there is nothing to write.
//!
//! Its verbs are declared in [`verbs`] (`reflect` and `docs` render them); its record
//! in [`record`].

use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

use async_trait::async_trait;
use fantastic_kernel::bundle::{BundleError, Handler, Reply};
use fantastic_kernel::{AgentId, Kernel};
use serde_json::{json, Map, Value};

pub mod record;
pub mod verbs;

/// What the bundle is for: its one short man text; how to call it is rendered from
/// its declared verbs (`docs`, `reflect`).
const MAN: &str = include_str!("res/man.txt");

/// This bundle's refusal and error texts (`res/refusals.txt`, #760).
static TEXTS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/refusals.txt"));

/// This bundle's text `key` with its parameters filled.
fn text(key: &str, params: &[(&str, &str)]) -> String {
    TEXTS.render(key, params)
}

/// What a `canvas_page` record's `verbs` field carries so the web host serves it:
/// the `read_stream` verb as it is declared (its argument schema).
#[must_use]
pub fn read_stream_declared() -> Value {
    let verb = verbs::VERBS
        .iter()
        .find(|v| v.name == "read_stream")
        .expect("read_stream is declared");
    json!({"read_stream": verb.schema()})
}

/// The `handler_module` this bundle registers under.
pub const HANDLER_MODULE: &str = "canvas_page.tools";

/// The canvas page's files, embedded at build time: (path under the page, bytes).
static PAGE_FILES: &[(&str, &[u8])] = include!(concat!(env!("OUT_DIR"), "/page_files.rs"));

/// The page's import map: the bare names its modules import (the vendored libraries), each mapped
/// to its file under the page. One file, read here and by the page's node units.
pub const IMPORT_MAP: &str = include_str!("../../../web/canvas/src/import_map.json");

/// The mount page: the import map, the stylesheets of xterm and KaTeX (what is drawn in a shadow
/// root copies them there; KaTeX's fonts load from `vendor/fonts/`), and the page's one entry module. Relative, so it loads under whatever id the agent
/// was given.
pub fn index_html() -> &'static str {
    static HTML: OnceLock<String> = OnceLock::new();
    HTML.get_or_init(|| {
        format!(
            "<!doctype html><html><head><meta charset=\"utf-8\"><title>Aisixteen Fantastic · canvas</title>\
             <link rel=\"icon\" type=\"image/png\" href=\"/_assets/favicon.png\">\n\
             <script type=\"importmap\">{}</script>\n\
             <link rel=\"stylesheet\" href=\"vendor/xterm.css\" data-fantastic-vendor=\"xterm\">\n\
             <link rel=\"stylesheet\" href=\"vendor/katex.min.css\" data-fantastic-vendor=\"katex\"></head>\n\
             <body><script type=\"module\" src=\"client/boot.js\"></script></body></html>\n",
            IMPORT_MAP.trim()
        )
    })
}

/// Every served file: the page's files plus `index.html` and [`FILE_HEAD`].
fn files() -> &'static BTreeMap<String, Vec<u8>> {
    static FILES: OnceLock<BTreeMap<String, Vec<u8>>> = OnceLock::new();
    FILES.get_or_init(|| {
        let mut out: BTreeMap<String, Vec<u8>> = PAGE_FILES
            .iter()
            .map(|(name, bytes)| ((*name).to_string(), bytes.to_vec()))
            .collect();
        out.insert("index.html".into(), index_html().as_bytes().to_vec());
        out.insert(
            FILE_HEAD.into(),
            fantastic_file::HEAD_JS.as_bytes().to_vec(),
        );
        out
    })
}

/// Where the page serves the file bridge's header logic (`fantastic_file::HEAD_JS`): a module of
/// the file bridge's crate, outside the page's folder, so a page module imports it by the bare
/// name the import map gives it (`@fantastic/file_head.mjs`), never by a path out of the page.
pub const FILE_HEAD: &str = "shared/file_head.mjs";

/// The agent's renderer (an ES module, `export const mount`): its address, the canvases it opens,
/// the files it serves (#1467).
const RENDERER: &str = include_str!("page_renderer.js");

/// The bundle. Stateless: the page is in the binary.
#[derive(Default)]
pub struct CanvasPageBundle;

fn read_stream(a: &verbs::ReadStream) -> (Value, Option<Vec<u8>>) {
    let path = a.path.as_str();
    let Some(bytes) = files().get(path) else {
        let served: Vec<_> = files().keys().collect();
        return (
            json!({
                "error": text("no_file", &[("path", &format!("{path:?}")), ("served", &format!("{served:?}"))]),
                "reason": "not_found",
            }),
            None,
        );
    };
    let size = bytes.len() as u64;
    let offset = a.offset.min(size);
    let length = a.length.unwrap_or(size - offset);
    let end = offset.saturating_add(length).min(size);
    let body = bytes[offset as usize..end as usize].to_vec();
    (
        json!({"path": path, "offset": offset, "next_offset": end, "eof": end >= size, "size": size}),
        Some(body),
    )
}

fn reflect(agent_id: &AgentId) -> Value {
    json!({
        "id": agent_id.as_str(),
        "sentence": MAN,
        "files": files().keys().collect::<Vec<_>>(),
    })
}

#[async_trait]
impl Handler for CanvasPageBundle {
    type Call = verbs::Call;

    fn name(&self) -> &str {
        "canvas_page"
    }

    fn man(&self) -> &'static str {
        MAN
    }

    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        verbs::VERBS
    }

    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        &record::RECORD
    }

    /// What the agent serves, drawn (`page_renderer.js`).
    fn renderer(&self, _record: &Map<String, Value>) -> Option<String> {
        Some(RENDERER.to_string())
    }

    async fn handle(
        &self,
        agent_id: &AgentId,
        call: Self::Call,
        _kernel: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        Ok(Some(match call {
            verbs::Call::Reflect(_) => reflect(agent_id),
            // Text-only callers get the head; the bytes ride a binary reply.
            verbs::Call::ReadStream(a) => read_stream(&a).0,
        }))
    }

    async fn handle_binary(
        &self,
        agent_id: &AgentId,
        call: Self::Call,
        _body: Option<fantastic_kernel::Blob>,
        kernel: &Arc<Kernel>,
    ) -> Result<(Reply, Option<fantastic_kernel::Blob>), BundleError> {
        if let verbs::Call::ReadStream(a) = &call {
            // the chunk rides at the reply's `bytes` key, as the file bridge's does
            let (head, body) = read_stream(a);
            return Ok((
                Some(head),
                body.map(|b| fantastic_kernel::Blob::key("bytes", b)),
            ));
        }
        Ok((self.handle(agent_id, call, kernel).await?, None))
    }
}

/// The descriptions of this crate's verb and record schemas, by key (#760).
pub(crate) static SCHEMA_TEXTS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/schema.txt"));

#[cfg(test)]
mod tests {
    use super::*;

    /// The bundle's resource file loads, and every call names a key it holds with exactly its
    /// parameters (#760).
    #[test]
    fn the_texts_match_their_calls() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let problems = fantastic_kernel::refusal::check::check_sources(&TEXTS, &root);
        assert!(problems.is_empty(), "{problems:#?}");
    }

    #[test]
    fn renderer_is_declared() {
        let src = Handler::renderer(&CanvasPageBundle, &Map::new()).expect("a renderer");
        assert!(src.contains("export const mount = (ctx"), "{src}");
        assert!(src.contains("class PageVM"), "{src}");
    }

    fn rs(path: &str, offset: Option<u64>, length: Option<u64>) -> verbs::ReadStream {
        verbs::ReadStream {
            path: path.into(),
            offset: offset.unwrap_or(0),
            length,
        }
    }

    #[test]
    fn the_page_head_links_the_favicon() {
        let head = index_html().split("</head>").next().unwrap();
        assert!(
            head.contains(r#"<link rel="icon" type="image/png" href="/_assets/favicon.png">"#),
            "the head carries the icon link: {head}"
        );
    }

    #[test]
    fn the_embedded_page_is_its_module_files_and_its_index() {
        let f = files();
        for name in [
            "index.html",
            "client/boot.js",
            "client/index.js",
            "client/vm.js",
            "import_map.json",
            "debug.js",
            "vendor/three.module.js",
            "vendor/xterm.js",
            "vendor/xterm.css",
            "vendor/addon-fit.js",
            "vendor/addon-webgl.js",
            "vendor/signals-core.js",
            "vendor/katex.mjs",
            "vendor/katex.min.css",
        ] {
            assert!(f.contains_key(name), "{name} is served: {:?}", f.keys());
        }
        assert!(
            f.keys().all(|k| !k.ends_with(".ts")),
            "no TypeScript is served"
        );
        let (head, body) = read_stream(&rs("client/index.js", None, None));
        assert_eq!(head["eof"], json!(true), "{head}");
        assert_eq!(body.unwrap(), f["client/index.js"]);
    }

    /// The mount page carries the import map, and every file the map names is served.
    #[test]
    fn the_import_map_names_every_vendored_library_and_each_is_served() {
        let map: Value = serde_json::from_str(IMPORT_MAP).unwrap();
        let imports = map["imports"].as_object().unwrap();
        for name in [
            "three",
            "@xterm/xterm",
            "@xterm/addon-fit",
            "@xterm/addon-webgl",
            "@preact/signals-core",
            "katex",
        ] {
            let file = imports[name].as_str().unwrap();
            let file = file.strip_prefix("./").unwrap();
            assert!(files().contains_key(file), "{name} -> {file} is served");
        }
        assert!(index_html().contains(IMPORT_MAP.trim()), "{}", index_html());
        assert!(
            index_html().contains("<script type=\"module\" src=\"client/boot.js\">"),
            "{}",
            index_html()
        );
    }

    /// KaTeX's stylesheet is linked, and every font it names first (`woff2`, which each browser the
    /// page runs in takes) is a served file beside it: the page fetches none from outside (#1353).
    #[test]
    fn every_font_of_the_katex_stylesheet_is_a_served_file() {
        assert!(
            index_html().contains("href=\"vendor/katex.min.css\" data-fantastic-vendor=\"katex\"")
        );
        let css = String::from_utf8(files()["vendor/katex.min.css"].clone()).unwrap();
        let mut fonts = 0;
        for face in css.split("@font-face{").skip(1) {
            let first = face
                .split("src:url(")
                .nth(1)
                .expect("a font face has a source");
            let file = first.split(')').next().unwrap();
            assert!(file.ends_with(".woff2"), "{file}");
            assert!(
                files().contains_key(&format!("vendor/{file}")),
                "{file} is served"
            );
            fonts += 1;
        }
        assert_eq!(fonts, 20);
        assert!(!css.contains("url(http"), "{css}");
    }

    /// The specifiers a module imports: each `from "x"`, `import "x"` and `import("x")`.
    fn imports_of(src: &str) -> Vec<String> {
        let mut out = Vec::new();
        for lead in ["from ", "import ", "import("] {
            for (i, _) in src.match_indices(lead) {
                let rest = &src[i + lead.len()..];
                let Some(q) = rest.chars().next().filter(|c| *c == '"' || *c == '\'') else {
                    continue;
                };
                if let Some(end) = rest[1..].find(q) {
                    out.push(rest[1..=end].to_string());
                }
            }
        }
        out
    }

    /// Every image background of the page's list (`bundles/backgrounds/list.js`, `images`) is a
    /// served file: the page fetches it by that path, beside the list.
    #[test]
    fn every_image_background_is_a_served_file() {
        let f = files();
        let list = String::from_utf8(f["bundles/backgrounds/list.js"].clone()).unwrap();
        let json = list
            .trim_end()
            .strip_prefix("export default ")
            .and_then(|s| s.strip_suffix(';'))
            .expect("the list module: `export default {…};`");
        let list: Value = serde_json::from_str(json).unwrap();
        let images = list["images"].as_array().expect("the list's images");
        assert!(!images.is_empty(), "the list has an image background");
        for image in images {
            let path = format!("bundles/backgrounds/{}", image["file"].as_str().unwrap());
            assert!(f.contains_key(&path), "{path} is served");
        }
    }

    /// Every import of every served module (the vendored libraries left out) loads in the
    /// browser: a relative one names a served file inside the page, a bare one a name of the
    /// import map. A path out of the page's folder is a 404, and it stops the whole page.
    #[test]
    fn every_import_of_a_served_module_is_a_served_file() {
        let map: Value = serde_json::from_str(IMPORT_MAP).unwrap();
        let imports = map["imports"].as_object().unwrap();
        let mut seen = 0;
        for (name, bytes) in files() {
            if name.starts_with("vendor/") || !(name.ends_with(".js") || name.ends_with(".mjs")) {
                continue;
            }
            let src = String::from_utf8_lossy(bytes);
            for spec in imports_of(&src) {
                seen += 1;
                let target = if spec.starts_with('.') {
                    let mut parts: Vec<&str> = name.split('/').collect();
                    parts.pop();
                    let mut out = true;
                    for seg in spec.split('/') {
                        match seg {
                            "." => {}
                            ".." => out &= parts.pop().is_some(),
                            s => parts.push(s),
                        }
                    }
                    assert!(out, "{name} imports {spec}: a path out of the page");
                    parts.join("/")
                } else {
                    let mapped = imports
                        .get(&spec)
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .or_else(|| {
                            imports
                                .iter()
                                .find(|(k, _)| k.ends_with('/') && spec.starts_with(k.as_str()))
                                .and_then(|(k, v)| {
                                    v.as_str().map(|v| format!("{v}{}", &spec[k.len()..]))
                                })
                        });
                    let Some(m) = mapped else {
                        panic!("{name} imports {spec}: no name of the import map");
                    };
                    m.trim_start_matches("./").to_string()
                };
                assert!(
                    files().contains_key(&target),
                    "{name} imports {spec}: {target} is not served"
                );
            }
        }
        assert!(seen > 0, "the scan found the page's imports");
        assert!(files().contains_key(FILE_HEAD));
    }

    /// The debug flag module follows the build's profile (#922).
    #[test]
    fn the_debug_flag_follows_the_profile() {
        let flag = String::from_utf8(files()["debug.js"].clone()).unwrap();
        assert_eq!(
            flag.contains("FANTASTIC_DEBUG = true"),
            cfg!(debug_assertions),
            "{flag}"
        );
    }

    /// A kernel holding the agent `id` (its bundle is the one under test).
    fn kernel_with(id: &str) -> std::sync::Arc<Kernel> {
        let kernel = Arc::new(Kernel::new());
        fantastic_kernel::test_support::register(
            &kernel,
            fantastic_kernel::Agent::new(
                AgentId::from(id),
                None,
                None,
                Default::default(),
                std::path::PathBuf::new(),
                false,
            ),
        );
        kernel
    }

    /// One call through the agent's entry: parsed and checked against the declared verbs
    /// first, then handled. The reply and its body.
    async fn ask(
        kernel: &Arc<Kernel>,
        id: &str,
        payload: Value,
    ) -> (Value, Option<fantastic_kernel::Blob>) {
        let (reply, body) = fantastic_kernel::Bundle::handle_binary(
            &CanvasPageBundle,
            &AgentId::from(id),
            Arc::new(payload),
            None,
            kernel,
        )
        .await
        .expect("handled");
        (reply.unwrap_or(Value::Null), body)
    }

    /// Every declared verb is checked by the agent's own entry: an unknown verb is
    /// refused naming what the agent answers, an unknown argument and a missing
    /// required one by name.
    #[tokio::test]
    async fn the_canvas_page_checks_every_call_against_its_declared_verbs() {
        let kernel = kernel_with("canvas_page");
        let r = ask(&kernel, "canvas_page", json!({"type": "zzz_nope"}))
            .await
            .0;
        assert_eq!(r["reason"], "unhandled", "{r}");
        for n in ["read_stream", "reflect"] {
            assert!(r["error"].as_str().unwrap().contains(n), "{n} in {r}");
        }
        for v in verbs::VERBS {
            let r = ask(
                &kernel,
                "canvas_page",
                json!({"type": v.name, "zzz_unknown": 1}),
            )
            .await
            .0;
            assert_eq!(
                (r["reason"].as_str(), r["arg"].as_str()),
                (Some("bad_arg"), Some("zzz_unknown")),
                "{}: {r}",
                v.name
            );
        }
        let r = ask(&kernel, "canvas_page", json!({"type": "read_stream"}))
            .await
            .0;
        assert_eq!(
            (r["reason"].as_str(), r["arg"].as_str()),
            (Some("missing_arg"), Some("path")),
            "{r}"
        );
        let r = ask(
            &kernel,
            "canvas_page",
            json!({"type": "read_stream", "path": 3}),
        )
        .await
        .0;
        assert_eq!(
            (r["reason"].as_str(), r["arg"].as_str()),
            (Some("bad_arg"), Some("path")),
            "{r}"
        );
        let r = ask(
            &kernel,
            "canvas_page",
            json!({"type": "read_stream", "path": "index.html", "offset": "start"}),
        )
        .await
        .0;
        assert_eq!(
            (r["reason"].as_str(), r["arg"].as_str()),
            (Some("bad_arg"), Some("offset")),
            "{r}"
        );
        let r = ask(
            &kernel,
            "canvas_page",
            json!({"type": "read_stream", "path": "/index.html"}),
        )
        .await
        .0;
        assert_eq!(
            (r["reason"].as_str(), r["arg"].as_str()),
            (Some("bad_arg"), Some("path")),
            "{r}"
        );
    }

    #[tokio::test]
    async fn reflect_and_read_stream_answer() {
        let kernel = kernel_with("canvas_page");
        let r = ask(&kernel, "canvas_page", json!({"type": "reflect"}))
            .await
            .0;
        assert_eq!(r["id"], "canvas_page", "{r}");
        assert!(
            r["files"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| f == "index.html"),
            "{r}"
        );
        let (head, body) = ask(
            &kernel,
            "canvas_page",
            json!({"type": "read_stream", "path": "index.html", "length": 6}),
        )
        .await;
        assert_eq!(head["next_offset"], json!(6), "{head}");
        assert_eq!(body.unwrap().bytes, index_html().as_bytes()[..6]);
        // the declaration the web host reads off the record names `read_stream`
        let declared = read_stream_declared();
        assert!(
            declared["read_stream"]["properties"].get("path").is_some(),
            "{declared}"
        );
        assert_eq!(
            declared["read_stream"]["required"],
            json!(["path"]),
            "{declared}"
        );
    }

    #[test]
    fn read_stream_pages_through_a_file_and_refuses_an_unknown_one() {
        let (head, body) = read_stream(&rs("index.html", Some(0), Some(10)));
        assert_eq!(head["next_offset"], json!(10));
        assert_eq!(head["eof"], json!(false));
        assert_eq!(body.unwrap(), index_html().as_bytes()[..10]);
        let (head, body) = read_stream(&rs("index.html", Some(10), None));
        assert_eq!(head["eof"], json!(true));
        assert_eq!(body.unwrap(), index_html().as_bytes()[10..]);
        let (head, body) = read_stream(&rs("../secret", None, None));
        assert_eq!(head["reason"], json!("not_found"));
        assert!(body.is_none());
    }

    /// The debug page hook's global (#922): `window.__fantastic`.
    const DEBUG_HOOK: &[u8] = b"__fantastic";

    /// THE RELEASE PAGE GUARD (#922): the page files that name the debug page hook's global as a
    /// whole name (`__fantasticNoise` and `__fantasticWebgl` are other names), in name order.
    fn naming_the_debug_hook<'a>(
        files: impl IntoIterator<Item = (&'a String, &'a Vec<u8>)>,
    ) -> Vec<String> {
        let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'$';
        let names = |bytes: &[u8]| {
            bytes.windows(DEBUG_HOOK.len()).enumerate().any(|(i, w)| {
                w == DEBUG_HOOK && bytes.get(i + DEBUG_HOOK.len()).is_none_or(|&b| !word(b))
            })
        };
        let mut out: Vec<String> = files
            .into_iter()
            .filter(|(_, bytes)| names(bytes))
            .map(|(name, _)| name.clone())
            .collect();
        out.sort();
        out
    }

    #[cfg(not(debug_assertions))]
    #[test]
    fn the_release_page_has_no_debug_hook() {
        assert_eq!(
            naming_the_debug_hook(files()),
            Vec::<String>::new(),
            "a release build serves no debug page hook (#922)"
        );
    }

    /// The negative control of [`the_release_page_has_no_debug_hook`]: on a debug build's page the
    /// guard fails, and names the page and its map.
    #[cfg(debug_assertions)]
    #[test]
    fn the_debug_page_carries_the_debug_hook_and_the_guard_names_it() {
        assert_eq!(
            naming_the_debug_hook(files()),
            ["bundles/canvas/page_hook.js"]
        );
    }

    #[test]
    fn the_release_page_guard_names_a_planted_hook_and_passes_the_other_names() {
        let planted: BTreeMap<String, Vec<u8>> = [
            (
                "a.js",
                &b"x;Object.defineProperty(w,\"__fantastic\",{value:h})"[..],
            ),
            (
                "b.js",
                b"globalThis.__fantasticNoise=1;window.__fantasticWebgl={}",
            ),
            ("c.js", b"window.__fantastic.state()"),
            ("d.js", b"ends with __fantastic"),
            ("e.js", b"__fantastic$x __fantastic_y __fantastic9"),
        ]
        .into_iter()
        .map(|(n, b)| (n.to_string(), b.to_vec()))
        .collect();
        assert_eq!(naming_the_debug_hook(&planted), ["a.js", "c.js", "d.js"]);
    }
}
