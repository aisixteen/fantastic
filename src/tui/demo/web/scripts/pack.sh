#!/bin/sh
# pack.sh — the demo as ONE self-contained file: dist/index.html, with its
# stylesheet and its script inlined. It opens from file://, deploys as a static
# site anywhere, and is what an html agent can hold.
#
# No bundler: the demo's modules are joined into one module script in the order
# below (each after what it imports), with their relative `import … from "./…"`
# lines dropped and their `export` keywords taken off. A module that imports from
# anywhere else, or a name two modules both declare, fails here or in the browser.
#
#   sh scripts/pack.sh            # → dist/index.html
set -eu

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
APP=$(CDPATH= cd -- "$SCRIPT_DIR/.." && pwd)
cd "$APP"

# every module, each after the ones it imports
MODULES="src/model.js src/geometry.js src/diagram.js src/player.js src/app.js
src/sections/ai_context.js src/sections/canvas.js src/sections/cli.js src/sections/kernel.js
src/sections/index.js src/main.js"

# every module of src/ is in the list (a new one must be placed)
for f in $(find src -name '*.js' | sort); do
  case " $(echo $MODULES) " in *" $f "*) ;; *) echo "pack.sh: $f is not in MODULES" >&2; exit 1 ;; esac
done

mkdir -p dist
BUNDLE="dist/demo.js"
: > "$BUNDLE"
for f in $MODULES; do
  if grep -E '^[[:space:]]*import[[:space:](]' "$f" | grep -vqE '^import \{[^}]*\} from "\./[^"]+";$'; then
    echo "pack.sh: $f has an import pack.sh cannot inline (one line, named, relative)" >&2
    exit 1
  fi
  printf '// %s\n' "$f" >> "$BUNDLE"
  grep -vE '^import \{[^}]*\} from "\./[^"]+";$' "$f" | sed -E 's/^export (async function|function|const|let|class) /\1 /' >> "$BUNDLE"
done
if grep -qE '^export ' "$BUNDLE"; then
  echo "pack.sh: an export pack.sh cannot inline:" >&2
  grep -nE '^export ' "$BUNDLE" >&2
  exit 1
fi

# a literal </script> inside the script would end the inline script early
if grep -q '</script' "$BUNDLE"; then
  echo "pack.sh: the script contains '</script' — it cannot be inlined." >&2
  exit 1
fi

OUT="dist/index.html"
awk -v css="src/style.css" -v js="$BUNDLE" '
  function slurp(f,   l, s) { s = ""; while ((getline l < f) > 0) s = s l "\n"; close(f); return s }
  index($0, "/*STYLE*/")  { sub(/\/\*STYLE\*\//, "");  printf "%s", substr($0, 1, index($0, "</style>") - 1); printf "%s", slurp(css); print substr($0, index($0, "</style>")); next }
  index($0, "/*SCRIPT*/") { sub(/\/\*SCRIPT\*\//, ""); printf "%s", substr($0, 1, index($0, "</script>") - 1); printf "%s", slurp(js); print substr($0, index($0, "</script>")); next }
  { print }
' src/page.html > "$OUT"
rm -f "$BUNDLE"
echo "pack.sh: demo → $APP/$OUT ($(wc -c < "$OUT" | tr -d ' ') bytes)"
