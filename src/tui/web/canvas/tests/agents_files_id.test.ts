import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import vm from "node:vm";

// THE FILES AGENT IS THE ONE THE RECORD NAMES (#1125): the agent list's record names it in
// `files_id`, its reflect hands it to the renderer, and the list pins and nests the file tree
// under that agent, whatever its id; with none named, no agent is the files agent.

const JS = fileURLToPath(new URL("../../../bundles/fantastic-agents/src/agents_renderer.js", import.meta.url));
const src = readFileSync(JS, "utf8").replace(/^export function mount/m, "function mount");

type Row = { kind: string; id?: string; depth: number };
type Api = {
  treeRows(...a: unknown[]): Row[];
  pinRows(...a: unknown[]): Row[];
};
const pure = vm.createContext({});
vm.runInContext(`${src}\nthis.api = { treeRows, pinRows };`, pure);
const api = (pure as unknown as { api: Api }).api;

type Node = { id: string; handler_module: string; children: Node[] };
const node = (id: string, handler_module: string, children: Node[] = []): Node => ({ id, handler_module, children });
const tree = node("root", "core.tools", [node("files", "file_bridge.tools"), node("docs", "file_bridge.tools")]);
const files = { on: true, lists: { ".": [{ name: "a.txt", dir: false }] }, open: {} };

test("the file tree nests under the agent the record names, not under one called files", () => {
  const rows = api.treeRows(tree, {}, {}, {}, {}, files, { filesId: "docs" });
  const at = rows.findIndex((r) => r.id === "docs");
  assert.ok(at >= 0);
  assert.equal(rows[at + 1].kind, "file", "the files sit under `docs`");
  const plain = rows.findIndex((r) => r.id === "files");
  assert.notEqual(rows[plain + 1]?.kind, "file", "`files` is just an agent");
});

test("the pinned files agent is the named one; none named pins nothing", () => {
  const pinned = api.pinRows(tree, {}, {}, {}, {}, { on: false }, "proj", { filesId: "docs" });
  assert.equal(pinned[0].id, "docs");
  assert.deepEqual(Array.from(api.pinRows(tree, {}, {}, {}, {}, { on: false }, "proj", {})), []);
});
