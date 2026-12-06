import { test } from "node:test";
import assert from "node:assert/strict";
import { AgentRoster } from "../src/bundles/files/agent_roster.ts";

// THE CANVAS'S AGENTS: what the tree's agent rows read of ITS CANVAS (its `$parent`):
// the full tree of one reflect, the canvas itself left out.

const node = (id: string, children: unknown[] = [], extra: Record<string, unknown> = {}) => ({ id, parent_id: null, handler_module: "x.tools", display_name: id, children, ...extra });

function rosterOn(reflect: () => Promise<unknown>): { r: AgentRoster; after: number[] } {
  const after: number[] = [];
  return { r: new AgentRoster(reflect, () => after.push(after.length + 1)), after };
}

test("the roster is every agent below the canvas, with its handler, display name and parent; the canvas itself is not one", async () => {
  const tree = node("canvas_root", [node("exec_1", [], { handler_module: "exec_bridge.tools", display_name: "shell", parent_id: "canvas_root" }), node("second", [node("card_1", [], { parent_id: "second" })])]);
  const { r, after } = rosterOn(async () => ({ id: "canvas_root", tree }));
  await r.request();
  assert.deepEqual([...r.byId.keys()].sort(), ["card_1", "exec_1", "second"]);
  assert.deepEqual(r.byId.get("exec_1"), { id: "exec_1", handler: "exec_bridge.tools", displayName: "shell", parentId: "canvas_root" });
  assert.equal(r.byId.get("card_1")?.displayName, "", "a display name equal to the id is none");
  assert.equal(r.done, true);
  assert.equal(r.error, null);
  assert.equal(after.length, 1, "the page is told once");
});

test("a refusal of the reflect is said and leaves no agents; a call that throws is said, and the roster is still done", async () => {
  const a = rosterOn(async () => ({ error: "canvas_root: reflect refused", reason: "unauthorized", hint: "hold reflect" }));
  await a.r.request();
  assert.equal(a.r.byId.size, 0);
  assert.equal(a.r.error, "canvas_root: reflect refused — hold reflect");
  assert.equal(a.r.done, true);

  const b = rosterOn(async () => {
    throw new Error("socket closed");
  });
  await b.r.request();
  assert.match(b.r.error ?? "", /socket closed/);
  assert.equal(b.r.done, true);
});

test("a reply with no tree, or a node with no id, has no agents", async () => {
  const a = rosterOn(async () => ({ id: "canvas_root" }));
  await a.r.request();
  assert.equal(a.r.byId.size, 0);
  const b = rosterOn(async () => ({ tree: node("canvas_root", [{ handler_module: "x.tools" }, node("")]) }));
  await b.r.request();
  assert.equal(b.r.byId.size, 0);
});

test("a request that lands while the reflect runs makes it run once more, and both requests share the one run; a second reflect forgets what the first found", async () => {
  let n = 0;
  const { r, after } = rosterOn(async () => ({ tree: node("canvas_root", n++ === 0 ? [node("a")] : [node("b")]) }));
  const first = r.request();
  const second = r.request();
  assert.equal(first, second);
  await first;
  assert.equal(n, 2);
  assert.equal(after.length, 2);
  assert.deepEqual([...r.byId.keys()], ["b"]);
});
