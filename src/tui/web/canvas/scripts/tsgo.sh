#!/bin/sh
# tsgo.sh — the TypeScript check with NO npm: typescript-go (`tsgo`, the Go port
# of tsc) at a pinned commit, built from source with the pinned Go toolchain,
# sha256-checked, then run with the caller's arguments.
#
#   sh scripts/tsgo.sh -p tsconfig.json     # typecheck (tsconfig has noEmit)
#   sh scripts/tsgo.sh --version            # the pin on stderr, tsgo's version on stdout
#
# The binary lives at tools/tsgo/<platform>/tsgo (untracked); a clean checkout
# builds it once (tools/tsgo/README.md). Needs Go ≥ 1.21 on PATH for that build
# (it fetches the pinned toolchain itself); after it, only sh and coreutils.
set -eu

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
APP=$(CDPATH= cd -- "$SCRIPT_DIR/.." && pwd)

# The pin: typescript-go commit 89d5d5b2849a, as its Go module pseudo-version,
# built by go1.26.11 with -trimpath and no cgo (the bytes SHA256SUMS names).
TSGO_COMMIT=89d5d5b2849a
TSGO_MODULE_VERSION=v0.0.0-20260820064610-89d5d5b2849a
GO_TOOLCHAIN=go1.26.11

sha256() {
  if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1" | awk '{print $1}'
  else shasum -a 256 "$1" | awk '{print $1}'; fi
}

EXE=""
case "$(uname -sm)" in
  "Darwin arm64")   PLAT=darwin-arm64 ;;
  "Darwin x86_64")  PLAT=darwin-x64 ;;
  "Linux x86_64")   PLAT=linux-x64 ;;
  "Linux aarch64")  PLAT=linux-arm64 ;;
  MINGW64_NT*" x86_64"|MSYS_NT*" x86_64") PLAT=win32-x64; EXE=.exe ;;
  *) echo "tsgo.sh: unsupported platform '$(uname -sm)'." >&2; exit 1 ;;
esac
TSGO="$APP/tools/tsgo/$PLAT/tsgo$EXE"
SUMS="$APP/tools/tsgo/SHA256SUMS"

if [ ! -x "$TSGO" ]; then
  if ! command -v go >/dev/null 2>&1; then
    echo "tsgo.sh: no tsgo at $TSGO, and no Go to build it." >&2
    echo "  install Go ≥ 1.21 (https://go.dev/dl/) and run again — it is built" >&2
    echo "  once, from pinned source, and sha-verified (tools/tsgo/README.md)." >&2
    exit 1
  fi
  GO_MINOR=$(go env GOVERSION | sed -n 's/^go1\.\([0-9]*\).*/\1/p')
  if [ -z "$GO_MINOR" ] || [ "$GO_MINOR" -lt 21 ]; then
    echo "tsgo.sh: Go $(go env GOVERSION) cannot fetch $GO_TOOLCHAIN (GOTOOLCHAIN needs Go ≥ 1.21)." >&2
    exit 1
  fi
  echo "tsgo.sh: building typescript-go $TSGO_COMMIT with $GO_TOOLCHAIN for ${PLAT}…" >&2
  GOTOOLCHAIN=$GO_TOOLCHAIN CGO_ENABLED=0 GOFLAGS=-trimpath \
    GOBIN="$APP/tools/tsgo/$PLAT" \
    go install "github.com/microsoft/typescript-go/cmd/tsgo@$TSGO_MODULE_VERSION" >&2
fi

# ── integrity gate: refuse a tampered/unpinned checker ──────────────────────
EXPECTED=$(awk -v p="$PLAT/tsgo$EXE" '$2==p {print $1}' "$SUMS")
if [ -z "$EXPECTED" ]; then
  echo "tsgo.sh: no SHA256SUMS entry for $PLAT/tsgo$EXE — add it (tools/tsgo/README.md)." >&2
  exit 1
fi
GOT=$(sha256 "$TSGO")
if [ "$EXPECTED" != "$GOT" ]; then
  echo "tsgo.sh: tsgo sha256 MISMATCH — refusing to run." >&2
  echo "  expected $EXPECTED" >&2
  echo "  got      $GOT" >&2
  exit 1
fi
echo "tsgo.sh: typescript-go $TSGO_COMMIT ($TSGO_MODULE_VERSION, $GO_TOOLCHAIN, $PLAT) verified." >&2

exec "$TSGO" "$@"
