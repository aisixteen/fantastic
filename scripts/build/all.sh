#!/bin/sh
# Every runtime's artifact, one profile.
. "$(dirname "$0")/common.sh"
parse_args "$@"
[ -z "$OUT" ] || { echo "build/all: --out names ONE file; drop it" >&2; exit 2; }

sh "$REPO/scripts/build/rust.sh" --profile "$PROFILE"
