#!/bin/sh
# Regenerate the vendored sources of the Flatpak manifest (#82) after a lockfile changes:
#
#   sh packaging/flatpak/generate-sources.sh
#
# Writes next to this script:
#   cargo-sources.json      the crates of src/app/Cargo.lock   (the desktop app)
#   cargo-sources-cli.json  the crates of src/Cargo.lock       (the canvas sidecar `fantastic`)
#
# Uses `fantastic-e2e flatpak-sources` (e2e/src/ci/flatpak.rs): the crate archives and
# their sha256 from the lockfile, in flatpak-builder's format. Needs cargo only.
set -eu
HERE="$(cd "$(dirname "$0")" && pwd)"
REPO="$(cd "$HERE/../.." && pwd)"
gen() { cargo run --manifest-path "$REPO/e2e/Cargo.toml" --locked --quiet -- flatpak-sources "$1" -o "$2"; }
gen "$REPO/src/app/Cargo.lock" "$HERE/cargo-sources.json"
gen "$REPO/src/Cargo.lock" "$HERE/cargo-sources-cli.json"
