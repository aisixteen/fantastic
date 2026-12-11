#!/bin/sh
# Writes the checksum file of one binary's artifacts (#599). Generic: any name.
#
#   sh <fantastic>/scripts/build/checksum.sh <binary>
#
# In the current directory, hashes every file named `<binary>`, `<binary>.*`
# or `<binary>-*` (the binary itself, `<binary>.exe`, its archives
# `<binary>-<target>.tar.gz` / `.zip`) with SHA-256, in byte order of the names
# (LC_ALL=C), writes them to `SHA256SUMS` there and prints that file. Each line
# is `<sha256>  <file name>`, the format `sha256sum -c` and `shasum -a 256 -c`
# read. No matching file is a refusal. Uses `sha256sum`, else `shasum -a 256`.
#
# The release workflow runs it in `dist/` with `fantastic`.
set -eu
export LC_ALL=C

[ $# -eq 1 ] && [ -n "$1" ] || { echo "usage: $(basename "$0") <binary>" >&2; exit 2; }
NAME="$1"

if command -v sha256sum >/dev/null 2>&1; then
  sum256() { sha256sum "$@"; }
else
  sum256() { shasum -a 256 "$@"; }
fi

set --
for f in "$NAME" "$NAME".* "$NAME"-*; do
  [ -f "$f" ] && [ "$f" != SHA256SUMS ] && set -- "$@" "$f"
done
[ $# -gt 0 ] || { echo "build/checksum: no file named $NAME, $NAME.* or $NAME-* in $(pwd)" >&2; exit 1; }

sum256 "$@" > SHA256SUMS.tmp
sort -k 2 SHA256SUMS.tmp > SHA256SUMS
rm -f SHA256SUMS.tmp
cat SHA256SUMS
