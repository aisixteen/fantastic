#!/bin/sh
# esbuild_pack.sh — roll a page into a sovereign, self-describing artifact with
# the vendored esbuild: <out.zip> = one <name>.js per entry (the entry and
# everything it imports inlined, no chunks) + its <name>.js.map.
#
# The caller names its output, its entries and the esbuild flags its page needs
# (vendor aliases, loaders) after `--`; every entry is packed with the same flags:
#
#   sh esbuild_pack.sh <out.zip> <entry.ts>=<name>.js [<entry.ts>=<name>.js …] [-- esbuild flags …]
#
# e.g. the canvas (scripts/pack.sh):
#   sh scripts/esbuild_pack.sh dist/canvas.zip \
#     src/bundle.ts=bundle.min.js src/client/index.ts=client.min.js \
#     -- --alias:three=./src/vendor/three.module.js --loader:.css=text …
#
# The zip is reproducible: SOURCE_DATE_EPOCH stamps its entries (zip.sh).
# Paths are relative to the CALLER's directory. PACK_PROFILE=release (default,
# minified) | debug (the same bundles, unminified — real identifiers in traces).
# The staged files stay in $(dirname out.zip)/pack/ for the caller's checks.
#
# NO npm, NO node, NO Python. The packer is the vendored, sha256-pinned esbuild
# Go binary under tools/esbuild/ (see tools/esbuild/README.md). The only other
# deps are coreutils: shasum/sha256sum, awk, grep, sed, zip (on Windows: Git for
# Windows' sh and tools, plus Info-ZIP `zip`).
set -eu

usage() {
  echo "usage: sh esbuild_pack.sh <out.zip> <entry.ts>=<name>.js [<entry.ts>=<name>.js …] [-- esbuild flags …]" >&2
  exit 2
}
[ "$#" -ge 2 ] || usage

# ── the caller's paths, made absolute before anything moves ─────────────────
CALLER=$(pwd)
# A drive-letter path (Windows, from build.rs) is absolute too; its backslashes
# become slashes so Git-for-Windows' sh and esbuild both read D:/a/b.
abs() { case "$1" in /*) printf '%s\n' "$1" ;; [A-Za-z]:[/\\]*) printf '%s\n' "$1" | tr '\\' '/' ;; *) printf '%s\n' "$CALLER/$1" ;; esac; }
ZIP=$(abs "$1")
shift

# ── the entries: <entry>=<name>.js, up to `--` ──────────────────────────────
ENTRIES=""
NAMES=""
while [ "$#" -gt 0 ] && [ "$1" != "--" ]; do
  case "$1" in *=*) ;; *) echo "esbuild_pack.sh: '$1' is not <entry.ts>=<name>.js" >&2; usage ;; esac
  NAME=${1##*=}
  case "$NAME" in
    ''|*/*|*\\*|*[!A-Za-z0-9._-]*) echo "esbuild_pack.sh: bad output name '$NAME' (a flat <name>.js)" >&2; exit 2 ;;
    *.js) ;;
    *) echo "esbuild_pack.sh: output name '$NAME' must end in .js" >&2; exit 2 ;;
  esac
  case " $NAMES " in *" $NAME "*) echo "esbuild_pack.sh: output name '$NAME' given twice" >&2; exit 2 ;; esac
  ENTRY=$(abs "${1%=*}")
  [ -f "$ENTRY" ] || { echo "esbuild_pack.sh: no entry at $ENTRY" >&2; exit 1; }
  ENTRIES="$ENTRIES$ENTRY=$NAME
"
  NAMES="${NAMES:+$NAMES }$NAME"
  shift
done
[ -n "$NAMES" ] || usage
[ "$#" -gt 0 ] && shift   # the `--`; what is left are the caller's esbuild flags
OUT="$(dirname "$ZIP")/pack"   # isolated staging dir beside the zip

# ── this script's home (<app>/scripts/) ─────────────────────────────────────
SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
APP=$(CDPATH= cd -- "$SCRIPT_DIR/.." && pwd)

# ── portable sha256 (darwin: shasum -a 256 / linux: sha256sum) ───────────────
sha256() {
  if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1" | awk '{print $1}'
  else shasum -a 256 "$1" | awk '{print $1}'; fi
}

# ── select the vendored esbuild for this platform ───────────────────────────
# Windows runs this under Git for Windows' sh (MSYS2), whose `uname -s` names
# the MSYS2 flavour and the NT build; Go names the binary `esbuild.exe` there.
EXE=""
case "$(uname -sm)" in
  "Darwin arm64")   PLAT=darwin-arm64 ;;
  "Darwin x86_64")  PLAT=darwin-x64 ;;
  "Linux x86_64")   PLAT=linux-x64 ;;
  "Linux aarch64")  PLAT=linux-arm64 ;;
  MINGW64_NT*" x86_64"|MSYS_NT*" x86_64") PLAT=win32-x64; EXE=.exe ;;
  *) echo "esbuild_pack.sh: unsupported platform '$(uname -sm)'. Vendor esbuild for it" \
          "under tools/esbuild/<platform>/ and add it to SHA256SUMS." >&2; exit 1 ;;
esac
ESBUILD="$APP/tools/esbuild/$PLAT/esbuild$EXE"
SUMS="$APP/tools/esbuild/SHA256SUMS"
# PROVISION it from pinned source when absent (a clean checkout, `cargo install`):
# the pinned esbuild release, built by the pinned Go toolchain, reproducibly
# (`-trimpath`, no cgo) — so the binary it makes is the one SHA256SUMS names,
# and the gate below verifies it like a vendored one. Go fetches the toolchain
# and the module through its checksum database. Needs Go ≥ 1.21 on PATH.
ESBUILD_VERSION=v0.25.0
GO_TOOLCHAIN=go1.23.4
if [ ! -x "$ESBUILD" ]; then
  if ! command -v go >/dev/null 2>&1; then
    echo "esbuild_pack.sh: no esbuild at $ESBUILD, and no Go to build it." >&2
    echo "  install Go ≥ 1.21 (https://go.dev/dl/) and build again — it is built" >&2
    echo "  once, from pinned source, and sha-verified (tools/esbuild/README.md)." >&2
    exit 1
  fi
  GO_MINOR=$(go env GOVERSION | sed -n 's/^go1\.\([0-9]*\).*/\1/p')
  if [ -z "$GO_MINOR" ] || [ "$GO_MINOR" -lt 21 ]; then
    echo "esbuild_pack.sh: Go $(go env GOVERSION) cannot fetch $GO_TOOLCHAIN (GOTOOLCHAIN needs Go ≥ 1.21)." >&2
    exit 1
  fi
  echo "esbuild_pack.sh: building esbuild $ESBUILD_VERSION with $GO_TOOLCHAIN for ${PLAT}…" >&2
  # Two builds of one checkout (cargo test and cargo clippy side by side) may both get here: each
  # builds into its own dir and renames the binary into place, so neither sees a half-written one.
  mkdir -p "$APP/tools/esbuild/$PLAT"
  STAGE=$(mktemp -d "$APP/tools/esbuild/$PLAT/.build.XXXXXX")
  GOTOOLCHAIN=$GO_TOOLCHAIN CGO_ENABLED=0 GOFLAGS=-trimpath \
    GOBIN="$STAGE" \
    go install "github.com/evanw/esbuild/cmd/esbuild@$ESBUILD_VERSION"
  mv -f "$STAGE/esbuild$EXE" "$ESBUILD"
  rm -rf "$STAGE"
fi

# ── integrity gate: refuse a tampered/unpinned packer ───────────────────────
EXPECTED=$(awk -v p="$PLAT/esbuild$EXE" '$2==p {print $1}' "$SUMS")
[ -n "$EXPECTED" ] || { echo "esbuild_pack.sh: no SHA256SUMS entry for $PLAT/esbuild$EXE" >&2; exit 1; }
GOT=$(sha256 "$ESBUILD")
if [ "$EXPECTED" != "$GOT" ]; then
  echo "esbuild_pack.sh: esbuild sha256 MISMATCH — refusing to run." >&2
  echo "  expected $EXPECTED" >&2
  echo "  got      $GOT" >&2
  exit 1
fi
echo "esbuild_pack.sh: esbuild $("$ESBUILD" --version) ($PLAT) verified."

# ── bundle: one file per entry, everything inlined, no chunks ───────────────
rm -rf "$OUT"; mkdir -p "$OUT"
case "${PACK_PROFILE:-release}" in
  release) MIN_FLAG="--minify" ;;
  debug)   MIN_FLAG="" ;;
  *) echo "esbuild_pack.sh: PACK_PROFILE must be release|debug, got '$PACK_PROFILE'" >&2; exit 1 ;;
esac
echo "esbuild_pack.sh: profile ${PACK_PROFILE:-release}."

# The caller's flags ride after ours; they resolve against the CALLER's dir.
while IFS= read -r SPEC; do
  [ -n "$SPEC" ] || continue
  ( cd "$CALLER" && "$ESBUILD" "${SPEC%=*}" \
    --bundle --format=esm --platform=browser --target=esnext \
    $MIN_FLAG --sourcemap \
    "$@" \
    --outfile="$OUT/${SPEC##*=}" </dev/null )
done <<EOF
$ENTRIES
EOF

# ── assert exactly one .js per entry (no chunk files), each with its map ────
WANT=$(printf '%s\n' $NAMES | wc -l | tr -d ' ')
JS_COUNT=$(ls "$OUT"/*.js 2>/dev/null | wc -l | tr -d ' ')
if [ "$JS_COUNT" != "$WANT" ]; then
  echo "esbuild_pack.sh: expected exactly $WANT .js, found $JS_COUNT (chunks?):" >&2
  ls "$OUT"/*.js >&2; exit 1
fi
FILES=""
for NAME in $NAMES; do
  [ -f "$OUT/$NAME" ] || { echo "esbuild_pack.sh: missing $NAME" >&2; exit 1; }
  [ -f "$OUT/$NAME.map" ] || { echo "esbuild_pack.sh: missing sourcemap $NAME.map" >&2; exit 1; }
  FILES="$FILES $NAME $NAME.map"
done

# ── zip (flat: each <name>.js then its map, in the order given) ─────────────
# Deterministic (zip.sh): fixed order, mode 644, no extra fields, entry times from
# SOURCE_DATE_EPOCH (default 1980-01-01 UTC).
mkdir -p "$(dirname "$ZIP")"
rm -f "$ZIP"
# shellcheck disable=SC2086 # names are checked flat [A-Za-z0-9._-]
sh "$SCRIPT_DIR/zip.sh" "$ZIP" "$OUT" $FILES

echo "esbuild_pack.sh: wrote $ZIP"
for NAME in $NAMES; do
  echo "  $NAME  $(wc -c < "$OUT/$NAME" | tr -d ' ')B  sha256=$(sha256 "$OUT/$NAME")"
done
unzip -l "$ZIP"
