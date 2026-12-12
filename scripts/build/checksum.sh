#!/bin/sh
# Writes the checksum file of one raw binary (#599). Generic: any name.
#
#   sh <fantastic>/scripts/build/checksum.sh <binary>
#
# In the current directory, hashes with SHA-256 the raw binary (the file named
# `<binary>` or `<binary>.exe`) and the release archives (`<binary>-*.tar.gz`,
# `<binary>-*.zip`), in byte order of the names (LC_ALL=C), writes the lines to
# `SHA256SUMS` there and prints that file. Each line is `<sha256>  <file name>`,
# the format `sha256sum -c` and `shasum -a 256 -c` read. No such file is a
# refusal. Uses `sha256sum`, else `shasum -a 256`.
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
for f in "$NAME" "$NAME.exe" "$NAME"-*.tar.gz "$NAME"-*.zip; do
  [ -f "$f" ] && [ "$f" != SHA256SUMS ] && set -- "$@" "$f"
done
[ $# -gt 0 ] || { echo "build/checksum: no file named $NAME, $NAME.exe, $NAME-*.tar.gz or $NAME-*.zip in $(pwd)" >&2; exit 1; }

sum256 "$@" > SHA256SUMS.tmp
sort -k 2 SHA256SUMS.tmp > SHA256SUMS
rm -f SHA256SUMS.tmp
cat SHA256SUMS
