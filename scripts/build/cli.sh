#!/bin/sh
# The `fantastic` CLI, built from `src/tui` with the release's backends.
#
#   sh scripts/build/cli.sh [--profile debug|release] [--target <triple>]
#
# `--target` defaults to the host's. Prints the program's path, last line:
# `src/target/<target>/<profile>/fantastic`. `release.sh` packs it.
. "$(dirname "$0")/common.sh"
parse_args "$@"
[ -z "$OUT" ] || { echo "cli.sh: takes no --out: it leaves the program under src/target" >&2; exit 2; }

#: The backends a release links (crate.sh links the same set).
FEATURES="vllm,ollama,responses,anthropic"

default_target
set -- --locked -p fantastic-tui --features "$FEATURES" --target "$TARGET"
[ "$PROFILE" = release ] && set -- --release "$@"
say "cargo build $*"
( cd "$REPO/src" && cargo build "$@" )
echo "$REPO/src/target/$TARGET/$PROFILE/fantastic$BIN_EXE"
