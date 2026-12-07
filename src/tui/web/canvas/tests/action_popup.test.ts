import { test } from "node:test";
import assert from "node:assert/strict";
import { COLS, PROGRAMS_ARGV, codingOf, exactLine, layout, move, tiles, withCoding } from "../src/bundles/canvas/action_popup.ts";
import type { Presets } from "../src/bundles/canvas/action_popup.ts";

const P: Presets = {};

test("empty: one group — host (terminal, python agent, mcp connector, file tree); every pick makes an agent", () => {
  const t = tiles("", P);
  assert.deepEqual(t.map((x) => x.label), ["terminal", "python agent", "mcp connector", "file tree"]);
  assert.deepEqual(t.find((x) => x.label === "file tree")!.pick, { kind: "files" });
  assert.deepEqual(t.find((x) => x.label === "python agent")!.pick, { kind: "bundle", starter: "python_agent" });
  assert.deepEqual([...new Set(t.map((x) => x.section))], ["host"]);
});

test("a kind typed exactly offers only that kind", () => {
  assert.deepEqual(tiles("terminal", P).map((x) => x.pick), [{ kind: "terminal" }]);
  assert.deepEqual(tiles("mcp connector", P).map((x) => x.pick), [{ kind: "mcp" }]);
});

test("grid moves: across by 1, down/up by a row, clamped", () => {
  // two groups: host 7 tiles (rows 0-1), page 3 tiles (row 2) — each group starts a row
  const g = layout([7, 3], COLS);
  assert.deepEqual(g.slice(5, 8), [{ row: 1, col: 0 }, { row: 1, col: 1 }, { row: 2, col: 0 }]);
  assert.equal(move(0, "ArrowRight", g), 1);
  assert.equal(move(0, "ArrowLeft", g), 0);
  assert.equal(move(0, "ArrowDown", g), COLS); // same column, next row
  // ↓ from row 1 col 1 lands on row 2 — the page group — col 1, not index 6 + COLS
  assert.equal(move(6, "ArrowDown", g), 8);
  // ↓ from row 0 col 4 into the shorter row 1: the nearest column (col 1)
  assert.equal(move(4, "ArrowDown", g), 6);
  // ↑ from the page group's col 2 back into host row 1: the nearest column
  assert.equal(move(9, "ArrowUp", g), 6);
  assert.equal(move(0, "ArrowUp", g), 0);
  assert.equal(move(0, "ArrowDown", []), 0);
});

test("fantastic on PATH: the FIRST of the coding agents", () => {
  const t = tiles("", { ...P, coding: [{ name: "fantastic", path: "/u/.local/bin/fantastic" }, { name: "claude", path: "/c" }] });
  const f = t.find((x) => x.label === "fantastic")!;
  assert.equal(f.section, "coding");
  assert.deepEqual(t.filter((x) => x.section === "coding").map((x) => x.label), ["fantastic", "claude"]);
  assert.deepEqual(f.pick, { kind: "coding", name: "fantastic", path: "/u/.local/bin/fantastic" });
});

test("coding agents found on PATH: their own group, after host, launching the full path", () => {
  const t = tiles("", { ...P, coding: [{ name: "claude", path: "/opt/bin/claude" }, { name: "aider", path: "/u/.local/bin/aider" }] });
  const coding = t.filter((x) => x.section === "coding");
  assert.deepEqual(coding.map((x) => x.label), ["claude", "aider"]);
  assert.deepEqual(coding[0]!.pick, { kind: "coding", name: "claude", path: "/opt/bin/claude" });
  assert.equal(coding[0]!.icon, "claude");
  assert.deepEqual([...new Set(t.map((x) => x.section))], ["host", "coding"]);
  assert.deepEqual(tiles("cl", { ...P, coding: [{ name: "claude", path: "/c" }] }).filter((x) => x.section === "coding").map((x) => x.label), ["claude"]);
});

test("exactLine: the exec allow-list entry for exactly one argv (shlex-joined, regex-escaped)", () => {
  assert.equal(exactLine(["/Users/me/.local/bin/claude"]), "/Users/me/\\.local/bin/claude");
  assert.equal(exactLine(["/opt/my tools/codex", "--x"]), "'/opt/my tools/codex' --x");
  assert.ok(new RegExp(`^${exactLine(["/a/b.c"])}$`).test("/a/b.c"));
  assert.ok(!new RegExp(`^${exactLine(["/a/b.c"])}$`).test("/a/bxc"));
});

test("codingOf: the coding agents in `command -v` output, in their order; no path, no tile", () => {
  const out = ["/opt/homebrew/bin/codex", "alias aider='python -m aider'", "/Users/me/.local/bin/claude", "", "  /usr/bin/opencode  ", "/x/claude", "/u/.local/bin/fantastic"].map((line) => ({ line }));
  out.push(7 as never, { line: 7 } as never);
  assert.deepEqual(codingOf(out), [
    { name: "fantastic", path: "/u/.local/bin/fantastic" },
    { name: "claude", path: "/Users/me/.local/bin/claude" },
    { name: "codex", path: "/opt/homebrew/bin/codex" },
    { name: "opencode", path: "/usr/bin/opencode" },
  ]);
  assert.deepEqual(codingOf([]), []);
  assert.deepEqual(codingOf(undefined), []);
  assert.deepEqual(codingOf(["/bin/ls"]), [], "not a coding agent");
});

test("withCoding: the found coding agents fill in the tiles; none yet keeps the presets", () => {
  const records = { terminal: { handler_module: "exec_bridge.tools" }, file: { handler_module: "file_bridge.tools" } };
  const got = withCoding({ records, sidebar: "sidebar", programs: "programs" }, [{ name: "claude", path: "/usr/bin/claude" }]);
  assert.deepEqual(got, { records, sidebar: "sidebar", programs: "programs", coding: [{ name: "claude", path: "/usr/bin/claude" }] });
  assert.deepEqual(tiles("claude", got).map((x) => x.pick), [{ kind: "coding", name: "claude", path: "/usr/bin/claude" }]);
  const p = { sidebar: "sidebar" };
  assert.equal(withCoding(p, undefined), p);
  assert.equal(withCoding(null, undefined), null);
  assert.deepEqual(withCoding(null, []), { coding: [] });
});

test("PROGRAMS_ARGV: the finder's one line, the blueprint's `allowed` entry for it", () => {
  assert.equal(exactLine([...PROGRAMS_ARGV]), "sh -c 'exec \"\\$SHELL\" -l -c \"command -v fantastic claude codex aider opencode\"'");
});
