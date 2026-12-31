#!/bin/sh
# The headless kernel, `fantastic_kernel`, in an archive of its own. This script IS the
# release recipe: `release.sh` packs the program it builds, the e2e stages it.
#
#   sh scripts/build/rust.sh [--profile debug|release] [--target <triple>] [--out <archive>]
#
# FANTASTIC_BUILD_FEATURES adds cargo features (e2e passes `scenario-probes`,
# which a shipped kernel deliberately does not carry).
. "$(dirname "$0")/common.sh"
parse_args "$@"
default_out rust

DIR="$REPO/src/lib/rust/target/$PROFILE"
set -- --locked --bin fantastic_kernel
[ "$PROFILE" = release ] && set -- --release "$@"
[ -n "${FANTASTIC_BUILD_FEATURES:-}" ] && set -- "$@" --features "$FANTASTIC_BUILD_FEATURES"
if [ -n "$TARGET" ]; then
  set -- "$@" --target "$TARGET"
  DIR="$REPO/src/lib/rust/target/$TARGET/$PROFILE"
fi
default_target

say "cargo build $*"
( cd "$REPO/src/lib/rust" && cargo build "$@" )
tar -czf "$OUT" -C "$DIR" "fantastic_kernel$BIN_EXE"
say "wrote $OUT"
echo "$OUT"
