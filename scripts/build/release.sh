#!/bin/sh
# ONE RELEASE ARCHIVE — what a GitHub Release ships for one target: every program
# `targets.json` names, `fantastic_agent.py`, a README and the LICENSE.
#
#   sh scripts/build/release.sh [--profile debug|release] [--target <triple>] [--out <archive>]
#
# `--target` defaults to the host's and must be one of `targets.json`. The archive is
# `dist/fantastic-<target>.tar.gz` (`.zip` for Windows), its files at its root.
# Version: FANTASTIC_VERSION, else the last git tag, else `dev`. Needs jq.
. "$(dirname "$0")/common.sh"
parse_args "$@"
default_target
is_target "$TARGET" || { echo "release.sh: $TARGET is not in scripts/build/targets.json: $(targets | tr '\n' ' ')" >&2; exit 2; }
case "$BIN_EXE" in .exe) EXT=zip ;; *) EXT=tar.gz ;; esac
[ -n "$OUT" ] || OUT="$REPO/dist/fantastic-$TARGET.$EXT"
default_out release "$EXT"

STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT
mkdir "$STAGE/files"
build() {  # <script> [args…]: its output on stderr, its last line (what it built) on stdout
  script="$1"; shift
  sh "$REPO/scripts/build/$script" --profile "$PROFILE" --target "$TARGET" "$@" > "$STAGE/log" || { cat "$STAGE/log" >&2; exit 1; }
  cat "$STAGE/log" >&2
  tail -n 1 "$STAGE/log"
}
for p in $(programs); do
  case "$p" in
    # each step a command of its own: in an `&&` list a failed build would not end the script
    fantastic)
      bin="$(build cli.sh)"
      cp "$bin" "$STAGE/files/" ;;
    fantastic_kernel)
      pack="$(build rust.sh --out "$STAGE/kernel.tar.gz")"
      tar -xzf "$pack" -C "$STAGE/files" ;;
    *) echo "release.sh: no build script for the program $p" >&2; exit 2 ;;
  esac
done

VERSION="${FANTASTIC_VERSION:-$(git -C "$REPO" describe --tags --abbrev=0 2>/dev/null | sed 's/^v//')}"
COMMIT="$(git -C "$REPO" rev-parse HEAD 2>/dev/null || echo unknown)"
sed -e "s|@VERSION@|${VERSION:-dev}|" -e "s|@COMMIT@|$COMMIT|" -e "s|@TARGET@|$TARGET|" \
  "$REPO/scripts/build/archive-readme.txt" > "$STAGE/files/README.txt"
cp "$REPO/src/lib/rust/crates/bundles/fantastic-py-agent/res/fantastic_agent.py" "$REPO/LICENSE" "$STAGE/files/"

rm -f "$OUT"
cd "$STAGE/files"
case "$EXT" in
  zip) zip -q "$OUT" ./* ;;
  # COPYFILE_DISABLE: macOS' tar would add a `._` file for each file with attributes
  *) COPYFILE_DISABLE=1 tar -czf "$OUT" -- * ;;
esac
say "wrote $OUT"
echo "$OUT"
