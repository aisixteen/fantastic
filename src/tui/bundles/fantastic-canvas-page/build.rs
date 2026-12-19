//! PACK THE CANVAS, then embed it. `src/tui/web/canvas/scripts/pack.sh` builds
//! `canvas.zip` (the page's `bundle.min.js` and the base thin client's
//! `client.min.js`) with the canvas's vendored, sha-pinned esbuild
//! (`scripts/esbuild_pack.sh`, `tools/esbuild`; POSIX sh, no npm, no node); the
//! zip is copied into OUT_DIR and `include_bytes!`d, so the binary carries the
//! whole page and nothing is written beside it.
//!
//! A failed pack FAILS THE BUILD — a binary without its page is not a build.
//!
//! The page follows the binary's profile: a build with debug assertions packs
//! `PACK_PROFILE=debug` (unminified, with the debug page hook `window.__fantastic`, #922),
//! any other `PACK_PROFILE=release` (minified, no hook; `pack.sh` fails a release pack that
//! names it).

use std::path::PathBuf;
use std::process::Command;

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets it"));
    let app = manifest
        .join("../../web/canvas")
        .canonicalize()
        .expect("the canvas app is in the tree");
    // Rebuild when the app, its pack scripts or the esbuild pin change. The pin is
    // the manifest, not `tools/` whole: the packer builds its binary under
    // `tools/esbuild/<platform>/` on a clean checkout, which must not re-trigger.
    for dir in [
        app.join("src"),
        app.join("scripts"),
        app.join("tools/esbuild/SHA256SUMS"),
    ] {
        println!("cargo:rerun-if-changed={}", dir.display());
    }
    println!("cargo:rerun-if-env-changed=SOURCE_DATE_EPOCH");
    // Pack into OUT_DIR, never the source tree: parallel builds of one checkout must not race.
    let pack_dir =
        PathBuf::from(std::env::var("OUT_DIR").expect("cargo sets it")).join("canvas-pack");
    std::fs::create_dir_all(&pack_dir).expect("create the pack dir under OUT_DIR");
    let zip = pack_dir.join("canvas.zip");
    // cargo sets CARGO_CFG_DEBUG_ASSERTIONS for a build script when the profile has debug assertions
    let profile = if std::env::var_os("CARGO_CFG_DEBUG_ASSERTIONS").is_some() {
        "debug"
    } else {
        "release"
    };
    let out = Command::new("sh")
        .arg("scripts/pack.sh")
        // Forward slashes: Git-for-Windows sh mangles `D:\…` (esbuild_pack.sh makes it absolute).
        .arg(zip.to_string_lossy().replace('\\', "/"))
        .current_dir(&app)
        .env("PACK_PROFILE", profile)
        .output()
        .expect("sh runs");
    if !out.status.success() {
        panic!(
            "canvas pack failed:\n{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let dest = PathBuf::from(std::env::var("OUT_DIR").expect("cargo sets it")).join("canvas.zip");
    std::fs::copy(&zip, &dest).expect("copy canvas.zip into OUT_DIR");
}
