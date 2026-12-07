import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import vm from "node:vm";

// THE KERNEL LIST RENDERER (#871): its pure shaping (the agent's `kernels` -> rows).

const JS = fileURLToPath(new URL("../../../bundles/fantastic-kernels/src/kernels_renderer.js", import.meta.url));
const src = readFileSync(JS, "utf8");
const from = src.indexOf("// pure\n");
const to = src.indexOf("// end pure");
assert.ok(from >= 0 && to > from, "the renderer marks its pure block");
type Obj = Record<string, unknown>;
const ctx = vm.createContext({});
vm.runInContext(`${src.slice(from, to)}\nthis.api = { kernelRows };`, ctx);
const api = (ctx as { api: { kernelRows(list: unknown): Obj[] } }).api;
const plain = (v: unknown): Obj[] => JSON.parse(JSON.stringify(v)) as Obj[];

test("the rows: this kernel first and marked, then each connected kernel by short guid", () => {
  const rows = plain(api.kernelRows([{ guid: "99aabbccdd", via: "ws" }, { guid: "abcdef123456", name: "demo", here: true }, { guid: "" }, {}, null]));
  assert.equal(rows.length, 2, "a row with no guid is no kernel");
  assert.deepEqual([rows[0]!["here"], rows[0]!["mark"], rows[0]!["name"]], [true, "de", "demo"]);
  assert.deepEqual([rows[1]!["here"], rows[1]!["mark"], rows[1]!["name"], rows[1]!["guid"], rows[1]!["via"]], [false, "99", "99aabb", "99aabbccdd", "ws"]);
  assert.equal(plain(api.kernelRows([{ guid: "ab", name: "launch-week", here: true }]))[0]!["mark"], "lw", "a name of several words: its initials");
  assert.deepEqual(plain(api.kernelRows(undefined)), [], "no list: no rows");
});
