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

# unreached.awk on a fixture source (cfg(any(test, ...)) item, cfg(test) const, cfg(test) mod)
src="$here/fixtures/unreached_src/crates/fx/src/lib.rs"
lcov=$(mktemp)
{ echo "SF:$src"
  echo "FN:1,reached"; echo "FN:3,echo_script"; echo "FN:7,after_the_const"; echo "FN:12,in_tests"; echo "FN:16,after_mod"
  echo "FNDA:1,reached"; echo "FNDA:0,echo_script"; echo "FNDA:0,after_the_const"; echo "FNDA:0,in_tests"; echo "FNDA:0,after_mod"
  echo "FNH:1"; echo "DA:4,0"; echo "DA:8,0"; echo "DA:13,0"; echo "DA:17,0"; echo "end_of_record"
  echo "SF:/elsewhere/crates/other/src/lib.rs"; echo "FN:1,other"; echo "FNDA:0,other"; echo "FNH:0"; echo "DA:1,0"; echo "end_of_record"; } > "$lcov"
out=$(awk -v crate=fx -v cdir=crates/fx -f "$here/unreached.awk" "$lcov")
rm -f "$lcov"
has() { printf '%s\n' "$out" | grep -q -- "$2" && echo "ok   $1" || { echo "FAIL $1: $out"; fail=1; }; }
hasnot() { printf '%s\n' "$out" | grep -q -- "$2" && { echo "FAIL $1: $out"; fail=1; } || echo "ok   $1"; }
hasnot a_cfg_any_test_item_is_skipped 'echo_script'
hasnot a_cfg_test_mod_is_skipped 'in_tests'
has a_fn_after_a_cfg_test_const_is_listed '`after_the_const` at'
has a_fn_after_a_cfg_test_mod_is_listed '`after_mod` at'
has an_error_path_after_the_mod_is_listed 'lib.rs`: 17'
hasnot another_crates_file_is_not_listed 'other'

# a failing coverage run is named and fails llvm-cov.sh and check.sh
export PATH="$here/fixtures/fakebin:$PATH"
err=$("$here/llvm-cov.sh" good bad 2>&1 >/dev/null); rc=$?
if [ "$rc" = 1 ] && printf '%s' "$err" | grep -q 'failed for:.*bad'; then echo "ok   a_failed_run_fails_llvm_cov_and_is_named"; else echo "FAIL a_failed_run_fails_llvm_cov: $rc $err"; fail=1; fi
"$here/check.sh" good bad >/dev/null 2>&1; rc=$?
if [ "$rc" != 0 ]; then echo "ok   a_failed_run_fails_check"; else echo "FAIL a_failed_run_fails_check"; fail=1; fi
err=$("$here/llvm-cov.sh" nosuch 2>&1 >/dev/null); rc=$?
if [ "$rc" = 1 ] && printf '%s' "$err" | grep -q 'nosuch'; then echo "ok   an_unknown_crate_is_named"; else echo "FAIL an_unknown_crate: $rc $err"; fail=1; fi
exit $fail
