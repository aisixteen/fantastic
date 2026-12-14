#!/bin/sh
# Coverage drop check (#351). Not run by CI; run by hand on the rig.
# Usage: scripts/coverage/compare.sh <coverage.md> < measured
# `measured` is the table scripts/coverage/llvm-cov.sh prints (header, then
# "crate lines branches" rows). Every crate whose measured line coverage is
# below the number recorded in the "Unit coverage per crate" table of the doc
# is named with both numbers, and the exit status is 1. Equal or above passes.
# A measured crate with no recorded row is named on stderr and does not fail.
set -eu
[ "$#" = 1 ] || { echo "usage: compare.sh <coverage.md> < measured" >&2; exit 2; }
awk -v doc="$1" '
BEGIN {
  while ((getline line < doc) > 0) {
    if (match(line, /^\| Rust `[^`]+` \| [0-9.]+% /)) {
      split(line, p, "|")
      c = p[2]; sub(/^ *Rust `/, "", c); sub(/` *$/, "", c)
      v = p[3]; gsub(/[ %]/, "", v)
      rec[c] = v + 0; n++
    }
  }
  if (!n) { print "compare: no recorded crate rows in " doc > "/dev/stderr"; fatal = 1; exit 2 }
}
NR == 1 && $1 == "crate" { next }
NF >= 2 {
  c = $1; m = $2; gsub(/%/, "", m)
  seen++
  if (!(c in rec)) { printf "compare: %s measured %s%% has no recorded number\n", c, m > "/dev/stderr"; next }
  if (m + 0 < rec[c]) { printf "DROPPED %s: measured %s%% < recorded %s%%\n", c, m, rec[c]; bad = 1 }
}
END {
  if (fatal) exit 2
  if (!seen) { print "compare: no measured rows on stdin" > "/dev/stderr"; exit 2 }
  exit bad
}'
