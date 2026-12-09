import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

// tools/tsgo/SHA256SUMS pins the tsgo binary scripts/tsgo.sh builds and verifies. A
// platform with no line there cannot typecheck at all (tsgo.sh refuses to run), so
// every platform a developer works on must be pinned.

const sums = readFileSync(new URL("../tools/tsgo/SHA256SUMS", import.meta.url), "utf8");
const pins = new Map<string, string>();
for (const line of sums.split("\n")) {
  if (line.trim() === "") continue;
  const m = /^([0-9a-f]{64}) {2}(\S+)$/.exec(line);
  assert.ok(m, "malformed SHA256SUMS line: " + line);
  pins.set(m[2]!, m[1]!);
}

test("tsgo_is_pinned_on_linux_x64_and_the_apple_silicon_mac", () => {
  for (const file of ["linux-x64/tsgo", "darwin-arm64/tsgo"]) {
    assert.ok(pins.has(file), "tools/tsgo/SHA256SUMS has no checksum for " + file);
  }
});

test("no_two_platforms_share_a_tsgo_checksum", () => {
  assert.equal(new Set(pins.values()).size, pins.size);
});
