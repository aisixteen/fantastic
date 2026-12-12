#!/bin/sh
# Rebuilds one binary and compares it with a checksum file (#599). Generic: any
# cargo workspace, any binary name.
#
#   sh <fantastic>/scripts/build/verify.sh <binary> <SHA256SUMS> [cargo build args...]
#
# Run it from inside the cargo workspace, at the commit the checksum file was
# made from. It builds <binary> with `fixed-env.sh` (the same cargo build args
# the first build used), hashes the executable with `checksum.sh` in a fresh
# directory, and compares that line with the file's line for the same file name
# (`<binary>`, `<binary>.exe` on Windows). Exit 0: the same bytes. Exit 1: a
# different hash, or the file has no line for the executable.
#
# Making the checksum file the first time:
#
#   bin=$(sh <fantastic>/scripts/build/fixed-env.sh <binary> [cargo build args...])
#   mkdir -p dist && cp "$bin" dist/ && (cd dist && sh <fantastic>/scripts/build/checksum.sh <binary>)
set -eu

HERE=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
say() { echo "build/verify: $*" >&2; }

[ $# -ge 2 ] && [ -n "$1" ] && [ -n "$2" ] \
  || { echo "usage: $(basename "$0") <binary> <SHA256SUMS> [cargo build args...]" >&2; exit 2; }
BIN="$1"
SUMS="$2"
shift 2
[ -f "$SUMS" ] || { say "no checksum file $SUMS"; exit 2; }

EXE=$(sh "$HERE/fixed-env.sh" "$BIN" "$@" | tail -n 1)
FILE=$(basename "$EXE")

T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT
cp "$EXE" "$T/$FILE"
GOT=$( (cd "$T" && sh "$HERE/checksum.sh" "$BIN") | awk -v f="$FILE" '$2 == f { print $1 }')
WANT=$(awk -v f="$FILE" '$2 == f { print $1 }' "$SUMS")

[ -n "$WANT" ] || { say "$SUMS has no line for $FILE"; exit 1; }
if [ "$GOT" = "$WANT" ]; then
  say "$FILE matches $SUMS ($GOT)"
else
  say "$FILE differs: rebuilt $GOT, $SUMS says $WANT"
  exit 1
fi
