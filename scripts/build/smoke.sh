#!/bin/sh
# A RELEASE ARCHIVE, TRIED before it is uploaded: unpacked into an empty folder, it holds
# what `targets.json` says, both programs answer, the kernel boots a small tree as a daemon,
# a Python program agent in it starts, and the kernel stops when it is told to; `fantastic mcp`
# seeds a state folder, boots it and answers.
#
#   sh scripts/build/smoke.sh <archive>
#
# Runs the programs, so it must run on (or under an emulator of) the archive's target:
# RUN names one, a command put before each program. Needs jq and python3 (`python` on Windows).
. "$(dirname "$0")/common.sh"
[ $# -eq 1 ] && [ -f "$1" ] || { echo "usage: smoke.sh <archive>" >&2; exit 2; }
ARCHIVE="$(cd "$(dirname "$1")" && pwd)/$(basename "$1")"
TARGET="$(basename "$1" | sed -e 's/^fantastic-//' -e 's/\.tar\.gz$//' -e 's/\.zip$//')"
default_target
is_target "$TARGET" || { echo "smoke.sh: $(basename "$1") names no target of targets.json" >&2; exit 2; }

T="$(mktemp -d)"
trap 'rm -rf "$T"' EXIT
fail() { echo "smoke.sh: FAIL: $1" >&2; [ ! -f "$T/log" ] || cat "$T/log" >&2; exit 1; }
ok() { echo "smoke.sh: ok: $1"; }

mkdir "$T/a" "$T/w"
case "$ARCHIVE" in
  *.zip) unzip -q "$ARCHIVE" -d "$T/a" ;;
  *) tar -xzf "$ARCHIVE" -C "$T/a" ;;
esac
{ for p in $(programs); do echo "$p$BIN_EXE"; done; echo LICENSE; echo README.txt; echo fantastic_agent.py; } | LC_ALL=C sort > "$T/want"
( cd "$T/a" && ls -A ) | LC_ALL=C sort > "$T/got"
diff "$T/want" "$T/got" || fail "the archive's files differ (< wanted, > found)"
ok "the files: $(tr '\n' ' ' < "$T/got")"

cd "$T/w"
# with no terminal and no word, `fantastic` prints what it is and starts nothing
${RUN:-} "$T/a/fantastic$BIN_EXE" > "$T/log" 2>&1 < /dev/null || fail "fantastic does not run"
[ -s "$T/log" ] && [ ! -e .fantastic ] || fail "fantastic printed nothing, or left a state folder"
ok "fantastic answers"
${RUN:-} "$T/a/fantastic_kernel$BIN_EXE" --help > "$T/log" 2>&1 < /dev/null || fail "fantastic_kernel --help"
[ -s "$T/log" ] || fail "fantastic_kernel --help printed nothing"
ok "fantastic_kernel answers"

# A tree of the root, a store and one program agent with its two bridges.
PY=python3
command -v python3 >/dev/null 2>&1 || PY=python
mkdir -p .fantastic/agents/memory .fantastic/agents/hello/agents/run .fantastic/agents/hello/agents/files program
cp "$T/a/fantastic_agent.py" program/
cat > program/hello.py <<'PROGRAM'
import pathlib
import fantastic_agent as fa
pathlib.Path("started").write_text("yes")
fa.serve({"hello": lambda p: {"hello": True}})
PROGRAM
cat > .fantastic/agent.yaml <<'RECORD'
id: kernel_state
handler_module: kernel_state.tools
memory_store_id: memory
daemon: true
RECORD
cat > .fantastic/agents/memory/agent.yaml <<'RECORD'
id: memory
handler_module: ram_store.tools
parent_id: kernel_state
RECORD
cat > .fantastic/agents/hello/agent.yaml <<RECORD
id: hello
handler_module: py_agent.tools
parent_id: kernel_state
command: $PY
args: [hello.py]
folder: .
exec_bridge_id: run
file_bridge_id: files
verbs:
  hello: {doc: Says hello., schema: {type: object, properties: {}}}
RECORD
cat > .fantastic/agents/hello/agents/run/agent.yaml <<RECORD
id: run
handler_module: exec_bridge.tools
parent_id: hello
cwd: program
allowed: ["$PY hello.py"]
inherit_env: [PATH]
can:
  hello: {call: [result]}
RECORD
cat > .fantastic/agents/hello/agents/files/agent.yaml <<'RECORD'
id: files
handler_module: file_bridge.tools
parent_id: hello
root: program
allow: ["."]
RECORD

# The kernel stops at its input's end: the wait before the pipe ends when the program has
# started, or after 60 s.
( i=0; while [ ! -f program/started ] && [ $i -lt 60 ]; do sleep 1; i=$((i + 1)); done ) \
  | ${RUN:-} "$T/a/fantastic_kernel$BIN_EXE" --exit-on-stdin-eof > "$T/log" 2>&1 || fail "the kernel ended with an error"
grep -q '^\[kernel\] up' "$T/log" || fail "the kernel did not come up"
! grep -q 'is no grant entity' "$T/log" || fail "the grants of the kernel's agents do not hold"
ok "the kernel boots a tree and stops at its input's end"
[ -f program/started ] || fail "the program agent did not start"
ok "a program agent starts"

# `fantastic` boots its own tree: as an MCP server it answers `initialize`, then its input ends.
mkdir "$T/m" && cd "$T/m"
INIT='{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"smoke","version":"1"}}}'
( echo "$INIT"; i=0; while [ ! -s "$T/out" ] && [ $i -lt 60 ]; do sleep 1; i=$((i + 1)); done ) \
  | ${RUN:-} "$T/a/fantastic$BIN_EXE" mcp > "$T/out" 2> "$T/log" || fail "fantastic mcp ended with an error"
grep -q '"serverInfo"' "$T/out" || fail "fantastic mcp did not answer"
cat .fantastic/cli/kernel.log >> "$T/log"
! grep -q 'is no grant entity' "$T/log" || fail "the grants of fantastic's agents do not hold"
ok "fantastic mcp boots and answers"
