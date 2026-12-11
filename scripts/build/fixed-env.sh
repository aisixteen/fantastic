#!/bin/sh
# Builds ONE binary in a fixed environment, so two builds of the same commit
# give the same bytes (#599). Generic: any cargo workspace, any binary name.
#
#   sh <fantastic>/scripts/build/fixed-env.sh <binary> [cargo build args...]
#
# Run it from inside the cargo workspace that holds <binary> (cargo finds the
# workspace from the current directory). It runs
#
#   cargo build --locked --release --bin <binary> [cargo build args...]
#
# and prints the built executable's path on stdout, last line; cargo's own
# output goes to stderr. Extra args pass through unchanged (`-p`, `--features`,
# `--target`); with `--target <triple>` the executable is the one under
# `target/<triple>/release/`. This repository's CLI:
#
#   cd src && sh ../scripts/build/fixed-env.sh fantastic -p fantastic-tui \
#       --features vllm,ollama,responses,anthropic
#
# The fixed environment:
#   SOURCE_DATE_EPOCH   the caller's when set and numeric, else the commit time
#                       of HEAD (`git log -1 --format=%ct`); no git and no value
#                       is a refusal
#   TZ=UTC  LC_ALL=C  LANG=C  umask 022  CARGO_INCREMENTAL=0
#   RUSTFLAGS           the caller's, plus `--remap-path-prefix` mapping the
#                       workspace root to `.` and CARGO_HOME (default
#                       `$HOME/.cargo`) to `/cargo`, so no absolute checkout or
#                       registry path reaches the binary
#
# A different RUSTFLAGS, toolchain, `--target` or Cargo.lock gives different
# bytes; `verify.sh` compares builds made with the same ones.
set -eu

say() { echo "build/fixed-env: $*" >&2; }

[ $# -ge 1 ] && [ -n "$1" ] || { echo "usage: $(basename "$0") <binary> [cargo build args...]" >&2; exit 2; }
BIN="$1"
shift

ROOT=$(cargo locate-project --workspace --message-format plain) \
  || { say "no cargo workspace at $(pwd)"; exit 1; }
ROOT=$(dirname "$ROOT")

case "${SOURCE_DATE_EPOCH:-}" in
  ''|*[!0-9]*)
    SOURCE_DATE_EPOCH=$(git -C "$ROOT" log -1 --format=%ct 2>/dev/null) \
      || { say "SOURCE_DATE_EPOCH is unset and $ROOT is not a git checkout with a commit"; exit 1; }
    ;;
esac

export SOURCE_DATE_EPOCH TZ=UTC LC_ALL=C LANG=C CARGO_INCREMENTAL=0
umask 022
RUSTFLAGS="${RUSTFLAGS:+$RUSTFLAGS }--remap-path-prefix=$ROOT=. --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo"
export RUSTFLAGS

say "cargo build --locked --release --bin $BIN $* (SOURCE_DATE_EPOCH=$SOURCE_DATE_EPOCH)"
MSGS=$(cargo build --locked --release --bin "$BIN" --message-format=json-render-diagnostics "$@")

# The executable is the compiler-artifact message whose `executable` file is
# named <binary> (`<binary>.exe` on Windows).
EXE=$(printf '%s\n' "$MSGS" | sed -n 's/.*"executable":"\([^"]*\)".*/\1/p' \
  | while IFS= read -r p; do
      case "$(basename "$p")" in "$BIN"|"$BIN.exe") echo "$p" ;; esac
    done | tail -n 1)
[ -n "$EXE" ] && [ -f "$EXE" ] || { say "cargo reported no executable named $BIN"; exit 1; }
echo "$EXE"
