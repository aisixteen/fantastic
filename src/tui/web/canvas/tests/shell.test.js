import { test } from "node:test";
import assert from "node:assert/strict";
import { readShell } from "../src/bundles/shell.js";

// THE NATIVE SHELL'S FLAG (`globalThis.__FANTASTIC_SHELL__`): phases 3, 4, 6 and 7 read it.

const g = globalThis;
const VALID = { name: "tauri", os: "macos", webview: "wkwebview", backdrop: "native" };

function withFlag(flag, fn) {
  g.__FANTASTIC_SHELL__ = flag;
  try {
    return fn();
  } finally {
    delete g.__FANTASTIC_SHELL__;
  }
}

test("readShell is null without a flag, reads a valid one, and names the bad field", async () => {
  delete g.__FANTASTIC_SHELL__;
  assert.equal(readShell(), null);

  const flag = Object.freeze({ ...VALID });
  assert.equal(withFlag(flag, readShell), flag);
  const pick = async () => ["/a"];
  const withPick = Object.freeze({ ...VALID, os: "windows", webview: "webview2", backdrop: "web", pickFolder: pick });
  const read = withFlag(withPick, readShell);
  assert.equal(read?.pickFolder, pick);
  assert.deepEqual(await read.pickFolder(), ["/a"]);

  const bad = [
    [{ ...VALID, name: "" }, "name"],
    [{ ...VALID, name: 7 }, "name"],
    [{ ...VALID, os: "beos" }, "os"],
    [{ ...VALID, webview: "gecko" }, "webview"],
    [{ ...VALID, backdrop: "glass" }, "backdrop"],
    [{ ...VALID, pickFolder: "yes" }, "pickFolder"],
    ["tauri", "the flag"],
    [[VALID], "the flag"],
  ];
  for (const [flag, field] of bad) {
    assert.throws(
      () => withFlag(flag, readShell),
      (e) => e instanceof Error && e.message.startsWith(`__FANTASTIC_SHELL__: ${field} must be `),
      `${JSON.stringify(flag)} names ${field}`,
    );
  }
});
