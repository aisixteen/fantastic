#!/bin/sh
# Fails when a crate's unit line coverage is below the number recorded in
# docs/coverage.md (#351). Runs by hand on the rig; CI does not run it.
# Usage: scripts/coverage/check.sh [crate ...]   (default: every workspace member)
set -eu
here=$(cd "$(dirname "$0")" && pwd)
"$here/llvm-cov.sh" "$@" | "$here/compare.sh" "$here/../../docs/coverage.md"
