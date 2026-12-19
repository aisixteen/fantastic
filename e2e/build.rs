//! THE PROBE REGISTRY, discovered — adding a test is adding a directory.
//!
//! Every `<root>/<group>/<id>/probe.rs` under base's test roots (`e2e/tests`, the
//! kernel suite; `src/tui/e2e/tests`, the CLI's; `kiosk/e2e/tests`) becomes one module
//! of the runner binary. The generator is `src/probe_registry.rs`, the same one another
//! repo's harness binary calls from its own `build.rs`.

// the build script reads cargo's own variables
#![allow(clippy::disallowed_methods)]

#[path = "src/probe_registry.rs"]
mod probe_registry;

use std::path::PathBuf;

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let repo = manifest
        .parent()
        .expect("e2e/ sits in the repo")
        .to_path_buf();
    probe_registry::write(&repo, &probe_registry::BASE_ROOTS);
}
