import { test } from "node:test";
import assert from "node:assert/strict";
import * as api from "../../../bundles/fantastic-agents/src/agents_renderer.js";

// THE FILES AGENT IS THE ONE THE RECORD NAMES (#1125): the agent list's record names it in
// `files_id`, its reflect hands it to the renderer, and the list pins and nests the file tree
// under that agent, whatever its id; with none named, no agent is the files agent.

const node = (id, handler_module, children = []) => ({ id, handler_module, children });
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
