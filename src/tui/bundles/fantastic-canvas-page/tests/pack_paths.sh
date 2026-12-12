#!/bin/sh
# pack_paths.sh — the pack scripts' path handling and sanity checks, with NO real
# esbuild (none is vendored in a clean checkout), so it runs on any POSIX sh:
#   1. esbuild_pack.sh's abs() makes POSIX, relative and drive-letter zip paths
#      absolute (build.rs hands it D:/… on Windows);
#   2. the canvas pack.sh packs the page and the base thin client, checks both
#      where the packer stages them, and fails when one is missing, the page is
#      tiny, either still imports a vendor, a release pack names the debug page
#      hook (`__fantastic`, #922) or a debug pack does not.
# A stub packer stands in for esbuild_pack.sh and writes the files where the
# real one stages them: $(dirname ZIP)/pack/{bundle,client}.min.js.
# Run from anywhere: sh src/tui/bundles/fantastic-canvas-page/tests/pack_paths.sh
set -eu

HERE=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
CRATE=$(CDPATH= cd -- "$HERE/.." && pwd)
SRC=$(CDPATH= cd -- "$CRATE/../../.." && pwd)
ESBUILD_PACK="$SRC/tui/web/canvas/scripts/esbuild_pack.sh"
CANVAS_PACK="$SRC/tui/web/canvas/scripts/pack.sh"
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT
FAIL=0

# ── 1. abs() in esbuild_pack.sh, extracted and run as written ───────────────
ABS_LINE=$(grep '^abs() ' "$ESBUILD_PACK")
check_abs() {
  got=$(CALLER=/caller; eval "$ABS_LINE"; abs "$1")
  if [ "$got" = "$2" ]; then printf 'ok: abs %s -> %s\n' "$1" "$got"
  else printf 'FAIL: abs %s -> %s, want %s\n' "$1" "$got" "$2" >&2; FAIL=1; fi
}
check_abs '/tmp/x/canvas.zip' '/tmp/x/canvas.zip'
check_abs 'out/canvas.zip' '/caller/out/canvas.zip'
check_abs 'D:/a/b/canvas.zip' 'D:/a/b/canvas.zip'
check_abs 'D:\a\b\canvas.zip' 'D:/a/b/canvas.zip'

# ── 1b. esbuild_pack.sh zips through the deterministic zip.sh ───────────────
if grep -q 'zip\.sh' "$ESBUILD_PACK" && ! grep -Eq '^[^#]*[( ]zip -' "$ESBUILD_PACK"; then
  echo "ok: esbuild_pack.sh zips via zip.sh"
else echo "FAIL: esbuild_pack.sh must zip via zip.sh" >&2; FAIL=1; fi

# ── 1c. the canvas packs both entries, the page and the base thin client ────
if grep -q 'src/bundle\.ts=bundle\.min\.js' "$CANVAS_PACK" && grep -q 'src/client/index\.ts=client\.min\.js' "$CANVAS_PACK"; then
  echo "ok: canvas pack.sh names bundle.min.js and client.min.js"
else echo "FAIL: canvas pack.sh must pack src/bundle.ts and src/client/index.ts" >&2; FAIL=1; fi

# ── 2. canvas pack.sh against a stub packer, in a throwaway tree ────────────
mkdir -p "$T/src/tui/web/canvas/scripts"
cp "$CANVAS_PACK" "$T/src/tui/web/canvas/scripts/pack.sh"
cat > "$T/src/tui/web/canvas/scripts/esbuild_pack.sh" <<'STUB'
#!/bin/sh
# stub packer: stages $(dirname ZIP)/pack/{bundle,client}.min.js like the real one.
set -eu
case "$1" in /*|[A-Za-z]:[/\\]*) Z=$1 ;; *) Z="$(pwd)/$1" ;; esac
mkdir -p "$(dirname "$Z")/pack" "$(dirname "$Z")"
if [ "${STUB_MODE:-write}" != skip ]; then
  { head -c "${STUB_BYTES:-600000}" /dev/zero | tr '\0' 'a'; printf '%s' "${STUB_TAIL:-}"; } \
    > "$(dirname "$Z")/pack/bundle.min.js"
fi
if [ "${STUB_MODE:-write}" = write ]; then
  printf 'export const client = 1;%s' "${STUB_CLIENT_TAIL:-}" > "$(dirname "$Z")/pack/client.min.js"
fi
: > "$Z"
STUB

# run_pack <zip arg> <want exit> <want text in log or -> <label> [stub mode] [stub bytes] [stub tail] [client tail] [profile]
# stub mode: write (both files) | noclient (the page only) | skip (neither); profile: PACK_PROFILE (default release)
run_pack() {
  rc=0
  (export STUB_MODE=${5:-write} STUB_BYTES=${6:-600000} STUB_TAIL=${7:-} STUB_CLIENT_TAIL=${8:-} PACK_PROFILE=${9:-release}
   cd "$T/src/tui/web/canvas" && sh scripts/pack.sh "$1") > "$T/log" 2>&1 || rc=$?
  if [ "$rc" != "$2" ]; then
    echo "FAIL: $4: exit $rc, want $2" >&2; cat "$T/log" >&2; FAIL=1; return 0
  fi
  if [ "$3" != "-" ] && ! grep -q "$3" "$T/log"; then
    echo "FAIL: $4: log lacks '$3'" >&2; cat "$T/log" >&2; FAIL=1; return 0
  fi
  echo "ok: $4 (exit $rc)"
}

# (a) POSIX absolute zip: packs, bundle checks run and pass.
run_pack "$T/out-a/canvas.zip" 0 - "posix absolute"
[ -f "$T/out-a/pack/bundle.min.js" ] && [ -f "$T/out-a/pack/client.min.js" ] || { echo "FAIL: bundle or client not at out-a/pack" >&2; FAIL=1; }

# (b) relative zip: resolves against the app dir; bundle beside it.
run_pack "out-b/canvas.zip" 0 - "relative"
[ -f "$T/src/tui/web/canvas/out-b/pack/bundle.min.js" ] || { echo "FAIL: relative bundle missing" >&2; FAIL=1; }

# (c) missing bundle is a hard failure (the old check skipped it silently).
run_pack "$T/out-c/canvas.zip" 1 "no bundle at" "missing bundle fails" skip

# (d) tiny bundle (vendors not inlined) is a hard failure.
run_pack "$T/out-d/canvas.zip" 1 "vendors likely NOT inlined" "tiny bundle fails" write 1000

# (e) residual bare vendor import is a hard failure.
run_pack "$T/out-e/canvas.zip" 1 "residual bare vendor import" "residual import fails" write 600000 'import("three")'

# (f) the base thin client missing is a hard failure.
run_pack "$T/out-f/canvas.zip" 1 "no bundle at .*client.min.js" "missing client fails" noclient

# (g) a residual bare vendor import in the client is a hard failure.
run_pack "$T/out-g/canvas.zip" 1 "residual bare vendor import in client.min.js" "residual import in client fails" write 600000 '' 'import("@xterm/xterm")'

# (h) the debug page hook guard (#922): a release page that names the hook fails, naming it.
run_pack "$T/out-h/canvas.zip" 1 "debug page hook (__fantastic) is in the release bundle.min.js" "release page with the hook fails" write 600000 'Object.defineProperty(w,"__fantastic",{value:h})'

# (i) the same in the release client.
run_pack "$T/out-i/canvas.zip" 1 "debug page hook (__fantastic) is in the release client.min.js" "release client with the hook fails" write 600000 '' 'window.__fantastic'

# (j) other names that start with it are not the hook: a release page with them packs.
run_pack "$T/out-j/canvas.zip" 0 - "release page with __fantasticNoise packs" write 600000 'globalThis.__fantasticNoise=1;window.__fantasticWebgl={}'

# (k) a debug page that does not name the hook fails (the guard would be looking for a stale name).
run_pack "$T/out-k/canvas.zip" 1 "debug page hook (__fantastic) is not in the debug bundle.min.js" "debug page without the hook fails" write 600000 'globalThis.__fantasticNoise=1' '' debug

# (l) a debug page that names the hook packs.
run_pack "$T/out-l/canvas.zip" 0 - "debug page with the hook packs" write 600000 'Object.defineProperty(w,"__fantastic",{value:h})' '' debug

if [ "$FAIL" != 0 ]; then echo "pack_paths: FAILED" >&2; exit 1; fi
echo "ok: pack paths and bundle checks"
