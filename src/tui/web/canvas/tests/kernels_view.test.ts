import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import vm from "node:vm";
import { file, run } from "./view_harness.ts";

// THE KERNEL LIST VIEW (#871): its pure shaping (the agent's `kernels` -> rows), and its one model:
// it watches its own agent and reads the list again on `tree_changed`.

const HTML = fileURLToPath(new URL("../../../src/kern/kernels_view.html", import.meta.url));
const src = readFileSync(HTML, "utf8");
const from = src.indexOf("// pure\n");
const to = src.indexOf("// end pure");
assert.ok(from >= 0 && to > from, "the view marks its pure block");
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

test("the view watches its own agent alone and reads the list again when a kernel came or went", async () => {
  let peers: Obj[] = [];
  const h = run(file("src/tui/src/kern/kernels_view.html"), { agent: "kernels", cell: "view_sidebar" }, (target) => {
    if (target === "kernels") return { id: "kernels", kernels: [{ guid: "g1", name: "demo", here: true }, ...peers] };
    return { error: `unexpected read of ${target}` };
  });
  await h.settle();
  assert.deepEqual([...h.watches.keys()], ["kernels"], "one agent watched: its own");
  const reads = (): number => h.since(0).filter((s) => s.target === "kernels" && s.p["type"] === "reflect").length;
  assert.equal(reads(), 1, "one read at start");
  peers = [{ guid: "99aabbccdd", via: "ws" }];
  await h.publish("kernels", { type: "tree_changed" });
  assert.equal(reads(), 2, "a kernel came: read again");
  await h.publish("kernels", { type: "status_changed", agent: "c1", phase: "thinking" });
  assert.equal(reads(), 2, "anything else: nothing read");
});
