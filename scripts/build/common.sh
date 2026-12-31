# Shared by every `scripts/build/<runtime>.sh`. Sourced, never executed.
#
# ONE PLACE knows how to build each runtime's artifact. The release (built
# locally) and the e2e harness both call these scripts, so "e2e runs what we ship" is true by
# construction rather than by two lists that drift.
#
# Every script takes the same options and prints the artifact path it wrote:
#
#   --profile debug|release   default: release
#   --out <path>              default: dist/fantastic-<runtime>-<profile>.<ext>
#   --target <triple>         cli.sh, rust.sh, release.sh, app.sh, deb.sh: the rust target
#                             (default: the host's)
#
# THE RELEASE TARGETS are in ONE file, `targets.json`: the programs of an archive and, for
# each target, its CI runner (`os`), the runner whose e2e tests it (`e2e`), its container
# architecture (`arch`) and its desktop app (`app`, `app_os`, `app_e2e`). The scripts and
# the workflows read it.
#
# `release` is what the published artifact is built with; `debug` is the SAME
# command, product and packaging with the optimiser off (and, for ts, the
# minifier off). Nothing else differs.

set -eu

REPO="$(cd "$(dirname "$0")/../.." && pwd)"
PROFILE=release
OUT=""
TARGET=""

parse_args() {
  while [ $# -gt 0 ]; do
    case "$1" in
      --profile) PROFILE="${2:?--profile needs a value}"; shift 2 ;;
      --out)     OUT="${2:?--out needs a value}"; shift 2 ;;
      --target)  TARGET="${2:?--target needs a triple}"; shift 2 ;;
      -h|--help) usage; exit 0 ;;
      *) echo "$(basename "$0"): unknown option '$1'" >&2; usage >&2; exit 2 ;;
    esac
  done
  case "$PROFILE" in
    debug|release) ;;
    *) echo "$(basename "$0"): --profile must be debug|release, got '$PROFILE'" >&2; exit 2 ;;
  esac
}

usage() {
  echo "usage: $(basename "$0") [--profile debug|release] [--out <path>] [--target <triple>]"
}

# Default artifact path for a runtime, if --out was not given.
default_out() {
  [ -n "$OUT" ] || OUT="$REPO/dist/fantastic-$1-$PROFILE.${2:-tar.gz}"
  mkdir -p "$(dirname "$OUT")"
  # ABSOLUTE, ALWAYS. A recipe may `cd` into its product dir to pack, and
  # a relative `--out` would then
  # be written somewhere nobody asked for. Resolve it once, here, rather than
  # making every recipe remember.
  OUT="$(cd "$(dirname "$OUT")" && pwd)/$(basename "$OUT")"
}

say() { echo "build/$(basename "$0" .sh): $*"; }

# The target (default: the host's) and its programs' file suffix.
default_target() {
  [ -n "$TARGET" ] || TARGET="$(rustc -vV | sed -n 's/^host: //p')"
  case "$TARGET" in *-windows-*) BIN_EXE=.exe ;; *) BIN_EXE="" ;; esac
}

# `targets.json` read by jq; tr: jq on Windows ends its lines with CR LF.
from_targets() {
  command -v jq >/dev/null 2>&1 || { echo "$(basename "$0"): needs jq (it reads scripts/build/targets.json)" >&2; exit 2; }
  jq -r "$1" "$REPO/scripts/build/targets.json" | tr -d '\r'
}
targets() { from_targets '.targets[].target'; }
programs() { from_targets '.programs[]'; }
is_target() { targets | grep -qx -- "$1"; }
