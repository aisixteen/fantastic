//! Generate the container "head" page: ONE self-contained HTML showing all readmes
//! (main -> kernels -> containers) + the GitHub URL + how to drive the kernel. Plain
//! (readmes in `<pre>` sections), NO vendored markdown lib, no external assets.
//!
//!     fantastic-e2e gen-head > container/head/index.html
//!
//! The kernel's `/` is a 404 (the host renders nothing of its own). This head page is served
//! the one gated way: a read-only `file_bridge` over /opt/fantastic/head, reached at
//! `/head/file/index.html` (read_stream). No env back-channel reads it off disk.

use std::path::Path;

const GITHUB: &str = "https://github.com/aisixteen/fantastic";

/// (section group, title, repo-relative path): the order is the read order an LLM should
/// follow: main first, then each kernel, then the container.
pub const DOCS: &[(&str, &str, &str)] = &[
    ("Main", "Root — Aisixteen Fantastic", "README.md"),
    ("Kernels", "rust kernel", "src/lib/rust/README.md"),
    (
        "Containers",
        "container (this image)",
        "container/README.md",
    ),
];

const CSS: &str = "
:root{color-scheme:dark}
*{box-sizing:border-box}
body{margin:0;background:#0b0b12;color:#e5e5e5;
  font:14px/1.6 'SF Mono','Menlo',ui-monospace,monospace}
a{color:#9db4ff;text-decoration:none}a:hover{text-decoration:underline}
header{padding:28px 32px 8px}
h1{margin:0 0 4px;font-size:20px;letter-spacing:.12em}
.tag{color:#8a8aa0;margin:0 0 14px}
.how{background:#14141f;border:1px solid #23233a;border-radius:8px;
  padding:14px 18px;margin:0 32px 8px;max-width:980px;white-space:pre-wrap}
.how code{color:#b6f0c0}
nav{padding:8px 32px 18px;max-width:980px}
nav b{color:#8a8aa0;font-weight:600;letter-spacing:.1em}
nav ul{list-style:none;padding:0;margin:6px 0 0;columns:2}
nav li{margin:2px 0}
section{padding:8px 32px 0;max-width:980px}
section h2{font-size:15px;letter-spacing:.08em;border-bottom:1px solid #23233a;
  padding-bottom:6px;margin-top:26px}
pre{background:#0f0f18;border:1px solid #1d1d2e;border-radius:8px;
  padding:14px 16px;overflow:auto;white-space:pre-wrap;word-break:break-word}
footer{padding:24px 32px 48px;color:#6a6a80;max-width:980px}
";

fn how() -> String {
    format!(
        "# This is a Fantastic kernel — its own description IS the API.
# You are reading the container HEAD: every readme below, in read order.
#
# Drive it (no client library):
#   reflect (machine head):  POST /rest/kernel  {{\"type\":\"reflect\",\"readme\":true,\"bundles\":\"all\"}}
#   live verb calls (WS):    ws://<host>/web/ws
#   image tag:               ghcr.io/aisixteen/fantastic:latest
# Repo: {GITHUB}
"
    )
}

/// `html.escape(s, quote=True)`.
#[must_use]
pub fn escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&#x27;"),
            _ => o.push(c),
        }
    }
    o
}

/// A section anchor: alphanumerics lower-cased, anything else `-`, the ends trimmed.
#[must_use]
pub fn slug(s: &str) -> String {
    let m: String = s
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .collect();
    m.trim_matches('-').to_string()
}

/// The page, from the readmes under `repo` (a doc that is not there is left out).
#[must_use]
pub fn page(repo: &Path) -> String {
    let mut parts: Vec<String> = Vec::new();
    parts.push("<!doctype html><html lang=en><head><meta charset=utf-8>".into());
    parts.push("<meta name=viewport content='width=device-width,initial-scale=1'>".into());
    parts.push("<title>Fantastic — kernel head</title>".into());
    parts.push(format!("<style>{CSS}</style></head><body>"));
    parts.push("<header><h1>FANTASTIC — KERNEL HEAD</h1>".into());
    parts.push(format!(
        "<p class=tag>pull · run · read this page → an LLM figures out the rest from the kernels' own self-description · <a href='{GITHUB}'>{GITHUB}</a></p>"
    ));
    parts.push(format!("<div class=how>{}</div></header>", escape(&how())));

    // nav (grouped) — anchors filled by the sections below.
    let mut nav = vec!["<nav>".to_string()];
    let mut last_group: Option<&str> = None;
    let mut sections: Vec<String> = Vec::new();
    for (group, title, rel) in DOCS {
        let path = repo.join(rel);
        if !path.exists() {
            continue;
        }
        let sid = slug(&format!("{group}-{title}"));
        if last_group != Some(group) {
            if last_group.is_some() {
                nav.push("</ul>".into());
            }
            nav.push(format!("<b>{}</b><ul>", escape(group)));
            last_group = Some(group);
        }
        nav.push(format!(
            "<li><a href='#{sid}'>{}</a> <span style='color:#5a5a70'>{}</span></li>",
            escape(title),
            escape(rel)
        ));
        let body = escape(&String::from_utf8_lossy(
            &std::fs::read(&path).unwrap_or_default(),
        ));
        sections.push(format!(
            "<section id='{sid}'><h2>{} — {} <span style='color:#5a5a70;font-weight:400'>({})</span></h2><pre>{body}</pre></section>",
            escape(group),
            escape(title),
            escape(rel)
        ));
    }
    if last_group.is_some() {
        nav.push("</ul>".into());
    }
    nav.push("</nav>".into());
    parts.push(nav.concat());
    parts.push(sections.concat());
    parts.push(format!("<footer>Fantastic kernel head · generated from the repo readmes · <a href='{GITHUB}'>{GITHUB}</a></footer>"));
    parts.push("</body></html>".into());
    parts.concat()
}

/// `fantastic-e2e gen-head`: the page on stdout.
#[must_use]
pub fn main(argv: &[String]) -> i32 {
    if !argv.is_empty() {
        eprintln!("gen-head: takes no arguments (run it from anywhere; it reads the repo this binary was built from)");
        return 2;
    }
    use std::io::Write;
    let html = page(&crate::repo_root());
    let mut out = std::io::stdout().lock();
    if out
        .write_all(html.as_bytes())
        .and_then(|()| out.flush())
        .is_err()
    {
        return 1;
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_escape_spells_each_entity_exactly() {
        assert_eq!(
            escape("<a href=\"x\">&'</a>"),
            "&lt;a href=&quot;x&quot;&gt;&amp;&#x27;&lt;/a&gt;"
        );
    }

    #[test]
    fn slugs() {
        assert_eq!(slug("Kernels-rust kernel"), "kernels-rust-kernel");
        assert_eq!(
            slug("Main-Root — Aisixteen Fantastic"),
            "main-root---aisixteen-fantastic"
        );
    }

    #[test]
    fn the_page_carries_every_readme_the_container_smoke_looks_for() {
        let html = page(&crate::repo_root());
        assert!(html.starts_with("<!doctype html><html lang=en>"));
        assert!(html.contains("KERNEL HEAD"));
        assert!(html.contains("Aisixteen Fantastic"));
        for (_, _, rel) in DOCS {
            assert!(
                html.contains(&format!("({})", escape(rel))),
                "{rel} is a section"
            );
        }
        assert!(html.ends_with("</body></html>"));
    }

    #[test]
    fn a_missing_readme_is_left_out_and_so_is_its_group() {
        let d = std::env::temp_dir().join(format!("head-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("README.md"), "root <b>").unwrap();
        let html = page(&d);
        assert!(html.contains("<pre>root &lt;b&gt;</pre>"));
        assert!(!html.contains("Kernels"));
        assert!(!html.contains("Containers"));
        let _ = std::fs::remove_dir_all(&d);
    }
}
