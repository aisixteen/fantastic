#!/bin/sh
# pack.sh — the canvas page as a sovereign artifact: dist/canvas.zip =
#   bundle.min.js (+ .map)  the page: its views, three + xterm + xterm.css, all
#                           inlined, no chunks;
#   client.min.js (+ .map)  the base thin client (src/client/index.ts) as one ESM,
#                           for product pages (team's) that mount renderers.
#
# The packing is scripts/esbuild_pack.sh (the vendored, sha256-pinned esbuild —
# NO npm, NO node); this script names what the CANVAS packs: its entries, its
# output, and the flags its vendors need. Then it checks that the vendors really
# are inside.
#
#   sh scripts/pack.sh [out.zip]   # → dist/canvas.zip  (PACK_PROFILE=debug: unminified)
set -eu

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
APP=$(CDPATH= cd -- "$SCRIPT_DIR/.." && pwd)
cd "$APP"

# The output zip: arg 1 (build.rs passes a dir under OUT_DIR, so a cargo build
# writes nothing into the tree); default dist/canvas.zip, relative to the app.
# SOURCE_DATE_EPOCH passes through to the packer: the zip is byte-reproducible.
ZIP="${1:-dist/canvas.zip}"
sh "$SCRIPT_DIR/esbuild_pack.sh" "$ZIP" \
  src/bundle.ts=bundle.min.js \
  src/client/index.ts=client.min.js \
  -- \
  --alias:three=./src/vendor/three.module.js \
  --alias:@xterm/xterm=./src/vendor/xterm.js \
  --alias:@xterm/addon-fit=./src/vendor/addon-fit.js \
  --alias:@xterm/addon-webgl=./src/vendor/addon-webgl.js \
  --loader:.css=text \
  --loader:.html=text

# The packer stages in $(dirname ZIP)/pack. Make ZIP absolute the same way it
# does (POSIX or drive-letter).
case "$ZIP" in /*|[A-Za-z]:[/\\]*) ZABS=$ZIP ;; *) ZABS="$APP/$ZIP" ;; esac
STAGE="$(dirname "$ZABS")/pack"
BUNDLE="$STAGE/bundle.min.js"
CLIENT="$STAGE/client.min.js"
for f in "$BUNDLE" "$CLIENT"; do
  [ -f "$f" ] || { echo "pack.sh: no bundle at $f — the packer did not pack." >&2; exit 1; }
done

# ── no residual bare vendor imports (all must be inlined) ───────────────────
for f in "$BUNDLE" "$CLIENT"; do
  if grep -Eq 'import\(["'\''](three|@xterm/)' "$f" \
     || grep -Eq 'from[[:space:]]*"(three|@xterm/)' "$f"; then
    echo "pack.sh: residual bare vendor import in $(basename "$f") — NOT fully inlined." >&2
    exit 1
  fi
done

# ── sanity: vendors actually inlined in the page (three ~1.2MB + xterm ~0.5MB)
BYTES=$(wc -c < "$BUNDLE" | tr -d ' ')
if [ "$BYTES" -lt 500000 ]; then
  echo "pack.sh: bundle is only ${BYTES}B — vendors likely NOT inlined." >&2
  exit 1
fi
echo "pack.sh: canvas → $ZABS"
