//! EMBED THE CANVAS PAGE. The page is plain JS, served as native ES modules exactly as it is
//! written (no bundler): every file under `src/tui/web/canvas/src` is `include_bytes!`d into the
//! binary through a generated file list (`OUT_DIR/page_files.rs`), so the binary carries the
//! whole page and nothing is written beside it or into the tree.
//!
//! The page follows the binary's profile (#922): a build with debug assertions serves `debug.js`
//! with its flag true and serves the debug page hook (`bundles/canvas/page_hook.js`); any other
//! build serves `debug.js` as it is (false) and leaves the hook's module out.

use std::path::{Path, PathBuf};

/// The debug page hook's module, relative to the page's root: served by debug builds only.
const PAGE_HOOK: &str = "bundles/canvas/page_hook.js";
/// The page's debug flag module, relative to the page's root.
const DEBUG_FLAG: &str = "debug.js";

fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .expect("read a page dir")
        .map(|e| e.expect("a page dir entry").path())
        .collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            walk(root, &p, out);
            continue;
        }
        let rel = p
            .strip_prefix(root)
            .expect("under the page root")
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/");
        out.push((rel, p));
    }
}

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets it"));
    let root = manifest
        .join("../../web/canvas/src")
        .canonicalize()
        .expect("the canvas page is in the tree");
    println!("cargo:rerun-if-changed={}", root.display());
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("cargo sets it"));
    // cargo sets CARGO_CFG_DEBUG_ASSERTIONS for a build script when the profile has debug assertions
    let debug = std::env::var_os("CARGO_CFG_DEBUG_ASSERTIONS").is_some();
    let mut files = Vec::new();
    walk(&root, &root, &mut files);
    let mut list = String::from("&[\n");
    for (rel, path) in files {
        // every directory is watched by its own path: a file added or removed rebuilds
        if let Some(parent) = path.parent() {
            println!("cargo:rerun-if-changed={}", parent.display());
        }
        println!("cargo:rerun-if-changed={}", path.display());
        if rel == PAGE_HOOK && !debug {
            continue;
        }
        let path = if rel == DEBUG_FLAG && debug {
            let flag = out_dir.join("debug.js");
            std::fs::write(&flag, "export const FANTASTIC_DEBUG = true;\n")
                .expect("write the debug flag module");
            flag
        } else {
            path
        };
        let path = path.to_string_lossy().into_owned();
        list.push_str(&format!("    ({rel:?}, include_bytes!({path:?})),\n"));
    }
    list.push(']');
    std::fs::write(out_dir.join("page_files.rs"), list).expect("write the page file list");
}
