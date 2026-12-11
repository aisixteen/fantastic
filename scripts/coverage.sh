#!/bin/sh
# Unit line coverage of every Rust crate (#351): one `cargo llvm-cov` run per
# crate, that crate's own tests over that crate's own sources, printed as a
# markdown table in the shape of docs/coverage.md's "Unit coverage per crate
# and package".
#
#   sh scripts/coverage.sh
#
# The crates are the packages of the kernel workspace (src/lib/rust) and the
# product workspace (src). The desktop app (src/app), the e2e harness (e2e) and
# the kiosk (kiosk) are their own workspaces and are not measured here.
#
# A file counts toward the crate whose folder holds it most closely, so a
# bundle under src/tui/bundles/ is not counted again in fantastic-tui.
# cargo-llvm-cov leaves out tests/, examples/ and benches/ by default.
#
# Branch coverage needs a nightly toolchain (`cargo llvm-cov --branch`); on any
# other toolchain the branch column says "needs nightly".
#
# A crate whose tests fail gets "tests failed" in its row, the end of its
# llvm-cov output goes to stderr, and the script exits 1.
#
# Needs cargo-llvm-cov (`cargo install cargo-llvm-cov`), the llvm-tools-preview
# rustup component, and jq. Not run by CI.
set -eu

REPO="$(cd "$(dirname "$0")/.." && pwd)"
WORKSPACES="src/lib/rust src"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

branch=""
case "$(rustc -V)" in
  *nightly*) branch="--branch" ;;
esac

# every package as "<name> <folder>", both workspaces
for ws in $WORKSPACES; do
  cargo metadata --locked --no-deps --format-version 1 --manifest-path "$REPO/$ws/Cargo.toml" \
    | jq -r --arg ws "$ws" '.packages[] | "\(.name) \($ws) \(.manifest_path | rtrimstr("/Cargo.toml"))"'
done > "$TMP/packages"
jq -R -s 'split("\n") | map(select(. != "") | split(" ")[2])' "$TMP/packages" > "$TMP/dirs.json"

status=0
echo "| unit | line coverage | branch coverage |"
echo "|---|---|---|"
while read -r name ws dir; do
  # only the last run's profile data counts; the build is kept between crates
  cargo llvm-cov clean --profraw-only --manifest-path "$REPO/$ws/Cargo.toml"
  if cargo llvm-cov --manifest-path "$REPO/$ws/Cargo.toml" --package "$name" \
      --no-clean --locked --json --summary-only $branch > "$TMP/$name.json" 2> "$TMP/$name.log" < /dev/null; then
    jq -r --arg name "$name" --arg dir "$dir" --arg branch "$branch" --slurpfile dirs "$TMP/dirs.json" '
      # the package folder that holds a file most closely
      def owner($f): [$dirs[0][] as $d | select($f | startswith($d + "/")) | $d] | max_by(length);
      def pct($c; $n): if $n == 0 then "no lines" else "\((10000 * $c / $n | round) / 100)% (\($c)/\($n))" end;
      [.data[0].files[] | select(owner(.filename) == $dir) | .summary] as $s
      | ($s | map(.lines.covered) | add // 0) as $lc
      | ($s | map(.lines.count) | add // 0) as $ln
      | ($s | map(.branches.covered) | add // 0) as $bc
      | ($s | map(.branches.count) | add // 0) as $bn
      | "| Rust `\($name)` | \(pct($lc; $ln)) | \(if $branch == "" then "needs nightly" elif $bn == 0 then "no branches" else pct($bc; $bn) end) |"
    ' "$TMP/$name.json"
  else
    echo "| Rust \`$name\` | tests failed | tests failed |"
    status=1
  fi
done < "$TMP/packages"

if [ "$status" -ne 0 ]; then
  for log in "$TMP"/*.log; do
    name="$(basename "$log" .log)"
    if [ ! -s "$TMP/$name.json" ]; then
      echo >&2
      echo "== $name ==" >&2
      tail -n 40 "$log" >&2
    fi
  done
fi
exit $status
