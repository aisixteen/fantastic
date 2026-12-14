#!/bin/sh
# Unit line coverage per Rust crate (#351), by `cargo llvm-cov`. Not run by CI.
# Usage: scripts/coverage/llvm-cov.sh [crate ...]   (default: every workspace member)
# Needs cargo-llvm-cov, jq and the llvm-tools-preview rustup component.
# Prints one row per crate: crate, line coverage, branch coverage. Branch coverage
# is "n/a" unless the toolchain is nightly and LLVM_COV_BRANCH=1 is set.
set -eu
top=$(cd "$(dirname "$0")/../.." && pwd)
branch=""
[ "${LLVM_COV_BRANCH:-}" = 1 ] && branch="--branch"

# the two Cargo workspaces whose members are measured
workspaces="$top/src/lib/rust $top/src/tui"

printf '%-48s %10s %10s\n' crate lines branches
for ws in $workspaces; do
  cd "$ws"
  if [ "$#" -gt 0 ]; then
    crates="$*"
  else
    crates=$(cargo metadata --no-deps --format-version 1 --locked |
      jq -r '. as $m | .workspace_members[] as $id | $m.packages[] | select(.id == $id) | .name' | sort -u)
  fi
  for c in $crates; do
    out=$(cargo llvm-cov --locked $branch -p "$c" --summary-only --json 2>/dev/null) || continue
    printf '%s' "$out" | jq -r --arg c "$c" '
      .data[0].totals as $t
      | [$c, ($t.lines.percent | . * 100 | round / 100 | tostring + "%"),
         (if ($t.branches.count // 0) > 0 then ($t.branches.percent | . * 100 | round / 100 | tostring + "%") else "n/a" end)]
      | @tsv' | awk -F'\t' '{ printf "%-48s %10s %10s\n", $1, $2, $3 }'
  done
done
