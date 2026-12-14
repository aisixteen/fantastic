#!/bin/sh
# Selftest of compare.sh on the fixture table (#351). Usage: scripts/coverage/compare-selftest.sh
set -u
here=$(cd "$(dirname "$0")" && pwd)
doc="$here/fixtures/recorded.md"
fail=0
expect() { # name, want exit, want output pattern, measured file
  out=$("$here/compare.sh" "$doc" < "$4" 2>&1); rc=$?
  if [ "$rc" != "$2" ] || ! printf '%s\n' "$out" | grep -q -- "$3"; then
    echo "FAIL $1: exit $rc, output: $out"; fail=1
  else echo "ok   $1"; fi
}
expect equal_and_above_pass 0 '^$' "$here/fixtures/measured_ok.txt"
expect a_drop_is_named_with_both_numbers 1 'DROPPED fantastic-b: measured 79.99% < recorded 80%' "$here/fixtures/measured_drop.txt"
expect a_drop_to_zero_is_named 1 'DROPPED fantastic-c: measured 0% < recorded 0.5%' "$here/fixtures/measured_drop.txt"
out=$("$here/compare.sh" "$doc" < "$here/fixtures/measured_drop.txt" 2>&1); case "$out" in *fantastic-a*) echo "FAIL a_passing_crate_is_not_named"; fail=1;; *) echo "ok   a_passing_crate_is_not_named";; esac
expect an_unrecorded_crate_warns_and_passes 0 'fantastic-new measured 50% has no recorded number' "$here/fixtures/measured_new.txt"
expect empty_input_is_an_error 2 'no measured rows' /dev/null
exit $fail
