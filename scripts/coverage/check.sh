#!/bin/sh
# Fails when a crate's unit line coverage is below the number recorded in
# docs/coverage.md (#351), or when a crate's coverage run fails.
# Runs by hand on the rig; CI does not run it.
# Usage: scripts/coverage/check.sh [crate ...]   (default: every workspace member)
set -u
here=$(cd "$(dirname "$0")" && pwd)
out=$(mktemp)
trap 'rm -f "$out"' EXIT
run=0; cmp=0
"$here/llvm-cov.sh" "$@" > "$out" || run=$?
"$here/compare.sh" "$here/../../docs/coverage.md" < "$out" || cmp=$?
[ "$run" = 0 ] && [ "$cmp" = 0 ]
