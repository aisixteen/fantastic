//! kernel/readme_contract — a HOST bundle describes CAPABILITY only. NO MODEL, NO KERNEL.
//!
//! The decoupling rule: a host bundle's `readme.md` and the `sentence` an LLM reads off its
//! `reflect` must not name any frontend or client tech. The host is client-agnostic: it says
//! what it DOES and its verb and event surface; the FRONTEND bundle declares which host
//! capability it fronts, and the pairing is woven from those two self-descriptions.
//!
//! A static scan over `src/lib/rust/crates/bundles`:
//!
//!   1. every `readme.md` there (the root's own docs are exempt: it describes the two-kernel,
//!      browser model);
//!   2. every source line that sets a `sentence` literal, in the bundle sources (test files and
//!      examples are not the bundle contract).
//!
//! Neither holds a token of `DENY` (case-insensitive). The `web` bundle genuinely serves vendored
//! assets, so the asset file names are tolerated there; its prose must still avoid client framing.

use fantastic_e2e::probe::{Ctx, Probe};
use fantastic_e2e::verdict::{Checks, Outcome};
use fantastic_e2e::{oslayer, Result};
use std::collections::BTreeSet;
use std::path::Path;

pub const PROBE: Probe = Probe { id: "readme_contract", endpoints: &[], roster: &[], run: |ctx| Box::pin(main(ctx)) };

/// Client-intent tokens a HOST readme or sentence must not contain.
const DENY: [&str; 21] = [
    "xterm", "iframe", "ai_chat_webapp", "chat_ui", "settings_ui", "html_agent", "gl_agent", "telemetry_pane",
    "terminal_webapp", "canvas_webapp", "the ui", "chat ui", "ui state", "ui,", "browser frame", "browser-pastable",
    "browser-bus", "broadcastchannel", "transport.js", "browser", "javascript",
];
/// The root protocol doc describes the two-kernel / browser model.
const EXEMPT: [&str; 1] = ["fantastic-core/src/readme.md"];
/// Asset names the `web` bundle serves.
const WEB_ASSET_TOKENS: [&str; 2] = ["transport.js", "xterm"];
/// A source path that is a test or an example, not the bundle contract.
const TEST_MARKERS: [&str; 3] = ["/tests/", "/examples/", "/test_"];

fn leaks(text: &str, web: bool) -> Vec<&'static str> {
    let low = text.to_lowercase();
    DENY.iter().copied().filter(|w| low.contains(w) && !(web && WEB_ASSET_TOKENS.contains(w))).collect()
}

fn is_web(path: &str) -> bool {
    path.contains("/web/") || path.contains("fantastic-web/")
}

/// A bundle source that is a test file (`tests.rs`, `tests_*.rs`) or under a tests/examples dir.
fn is_test_source(path: &str) -> bool {
    let file = path.rsplit('/').next().unwrap_or("");
    file.starts_with("tests") || TEST_MARKERS.iter().any(|m| path.contains(m))
}

/// `(readme leaks, sentence leaks)` over `bundles`, each as `path[:line] :: what :: token`.
fn scan(root: &Path, repo: &Path) -> (BTreeSet<String>, BTreeSet<String>, usize, usize) {
    let (mut readmes, mut sentences) = (BTreeSet::new(), BTreeSet::new());
    let (mut n_readmes, mut n_sentences) = (0, 0);
    for f in oslayer::walk(root) {
        let rel = f.strip_prefix(repo).unwrap_or(&f).to_string_lossy().replace('\\', "/");
        if rel.contains("/target/") || EXEMPT.iter().any(|e| rel.contains(e)) {
            continue;
        }
        let name = f.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if name == "readme.md" {
            n_readmes += 1;
            for w in leaks(&oslayer::read_lossy(&f), is_web(&rel)) {
                readmes.insert(format!("{rel} :: readme :: {w:?}"));
            }
        } else if name.ends_with(".rs") && !is_test_source(&rel) {
            for (i, line) in oslayer::read_lossy(&f).lines().enumerate() {
                if line.to_lowercase().contains("sentence") && (line.contains('"') || line.contains('\'')) {
                    n_sentences += 1;
                    for w in leaks(line, is_web(&rel)) {
                        sentences.insert(format!("{rel}:{} :: sentence :: {w:?}", i + 1));
                    }
                }
            }
        }
    }
    (readmes, sentences, n_readmes, n_sentences)
}

async fn main(ctx: Ctx) -> Result<Outcome> {
    let root = ctx.repo.join("src/lib/rust/crates/bundles");
    let mut c = Checks::new();
    let (readmes, sentences, n_readmes, n_sentences) = scan(&root, &ctx.repo);
    println!("scanned {n_readmes} readme.md and {n_sentences} sentence lines under {}", root.display());
    c.need(n_sentences > 0, "the scan finds the bundles' `sentence` lines (a scan that reads nothing proves nothing)");
    c.need(readmes.is_empty(), format!("host readmes are client-agnostic: {:?}", readmes));
    c.need(sentences.is_empty(), format!("reflect sentences are client-agnostic: {:?}", sentences));
    Ok(c.outcome(&ctx.runtime))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_client_word_is_a_leak_and_a_web_asset_name_is_not() {
        assert_eq!(leaks("renders in a browser", false), vec!["browser"]);
        assert!(leaks("serves xterm.min.js", true).is_empty());
        assert_eq!(leaks("serves xterm.min.js", false), vec!["xterm"]);
        assert!(leaks("a store of records", false).is_empty());
    }

    #[test]
    fn test_sources_are_not_the_contract() {
        assert!(is_test_source("src/lib/rust/crates/bundles/fantastic-web/src/tests_two_way.rs"));
        assert!(is_test_source("src/lib/rust/crates/bundles/x/src/tests.rs"));
        assert!(!is_test_source("src/lib/rust/crates/bundles/fantastic-web/src/lib.rs"));
    }
}
