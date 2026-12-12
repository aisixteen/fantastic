import { test } from "node:test";
import assert from "node:assert/strict";
import {
  activationOf,
  agentRowInput,
  agentsGroupOf,
  decoOf,
  dragItemOf,
  hostLabelOf,
  newBadgeOf,
  rowKey,
  rowView,
  treeRowInput,
} from "../src/bundles/files/tree_view.ts";
import type { Deco, DecoInput, RowMarks } from "../src/bundles/files/tree_view.ts";

const marks0: RowMarks = { selected: null, cursor: null, marks: [], mac: false };
const input = (o: Partial<DecoInput> = {}): DecoInput => ({ id: "a1", rec: undefined, info: undefined, cells: [], hidden: false, viewed: false, fresh: false, ...o });
const loaded = (o: Partial<DecoInput> = {}): Deco => decoOf(input({ info: { id: "a1", handler: "ai_chat.tools", displayName: "" }, ...o }));

test("an agent's deco: the host record wins over the roster, and a display name equal to the id is none", () => {
  const a = decoOf(input({ rec: { handler_module: "exec_bridge.tools", display_name: "Shell" }, info: { id: "a1", handler: "ai_chat.tools", displayName: "Chat" } }));
  assert.equal(a.handler, "exec_bridge.tools");
  assert.equal(a.glyph, "⌨");
  assert.equal(a.dn, "Shell");
  assert.equal(a.loaded, true);
  assert.equal(decoOf(input({ info: { id: "a1", handler: "ai_chat.tools", displayName: "a1" } })).dn, "");
  assert.equal(decoOf(input({ rec: { handler_module: "" }, info: { id: "a1", handler: "ram_store.tools", displayName: "" } })).handler, "ram_store.tools", "an empty record field falls back");
  const none = decoOf(input());
  assert.equal(none.loaded, false);
  assert.equal(none.handler, "");
  assert.equal(none.glyph, "◇");
});

test("activating an agent: its first cell, else open it, else nothing (not loaded, or no handler)", () => {
  assert.deepEqual(activationOf(loaded(), ["c2", "c3"]), { view: "c2" });
  assert.deepEqual(activationOf(loaded(), []), { open: "a1" });
  assert.equal(activationOf(decoOf(input()), ["c1"]), null, "not loaded here: nothing");
  assert.equal(activationOf(decoOf(input({ rec: {} })), []), null, "loaded with no handler and no cell: nothing");
});

test("a folder row: its twisty both ways, its expanded state, its marks and its drag kind", () => {
  const node = { path: "src", name: "src", type: "dir" as const, status: "loaded" as const, stale: false };
  for (const open of [true, false]) {
    const v = rowView(treeRowInput({ path: "src", depth: 1, type: "dir", open, name: "src" }, node), { selected: "src", cursor: "src", marks: ["src"], mac: false });
    assert.equal(v.twisty, open ? "▾" : "▸");
    assert.equal(v.expanded, open);
    assert.deepEqual(v.classes, ["sel", "cur", "marked"]);
    assert.equal(v.kind, "dir");
    assert.equal(v.draggable, true);
    assert.equal(v.glyph, "📁");
    assert.equal(v.paddingLeft, 22);
    assert.equal(v.title, "src");
    assert.equal(v.go, null);
    assert.equal(v.del, null);
  }
});

test("a tree row: the project root, a file, the .fantastic folder, loading and a refusal", () => {
  const n = (status: "loaded" | "loading" | "error", error?: string) => ({ path: "", name: "", type: "dir" as const, status, stale: false, ...(error !== undefined ? { error } : {}) });
  const root = rowView(treeRowInput({ path: "", depth: 0, type: "dir", open: true, name: "" }, n("loaded")), marks0);
  assert.equal(root.name, "project");
  assert.equal(root.title, "the project folder");
  assert.equal(root.key, "");
  assert.equal(rowView(treeRowInput({ path: "", depth: 0, type: "dir", open: true, name: "" }, n("loading")), marks0).status, "…");
  const file = rowView(treeRowInput({ path: "a.txt", depth: 1, type: "file", open: false, name: "a.txt" }, { ...n("loading"), type: "file" }), marks0);
  assert.equal(file.status, "", "a file loading shows no ellipsis");
  assert.equal(file.twisty, "");
  assert.equal(file.glyph, "⋯");
  assert.equal(file.expanded, null);
  assert.equal(file.kind, "file");
  const fan = rowView(treeRowInput({ path: ".fantastic", depth: 1, type: "dir", open: false, name: ".fantastic" }, n("loaded")), marks0);
  assert.deepEqual(fan.classes, ["fantastic"]);
  const err = rowView(treeRowInput({ path: "x", depth: 1, type: "dir", open: false, name: "x" }, n("error", "no access")), marks0);
  assert.equal(err.status, "✕");
  assert.ok(err.classes.includes("err"));
  assert.equal(err.title, "x — no access");
});

test("an agent row: its marks, counts and status as its cells, view and freshness change", () => {
  const cases: [Partial<DecoInput>, string[], string, string][] = [
    [{}, ["agent", "host"], "", "loaded"],
    [{ cells: ["c1"] }, ["agent", "host", "has-cell"], "", "1 cell"],
    [{ cells: ["c1", "c2"] }, ["agent", "host", "has-cell"], "2", "2 cells"],
    [{ cells: ["c1"], hidden: true }, ["agent", "host", "hidden"], "", "1 cell"],
    [{ cells: ["c1"], viewed: true }, ["agent", "host", "has-cell", "viewed"], "", "viewed"],
    [{ fresh: true }, ["agent", "host", "fresh"], "new", "loaded"],
  ];
  for (const [o, classes, count, status] of cases) {
    const v = rowView(agentRowInput(loaded(o)), marks0);
    assert.deepEqual(v.classes, classes, JSON.stringify(o));
    assert.equal(v.count, count);
    assert.equal(v.status, status);
    assert.equal(v.key, "agent:a1");
    assert.equal(v.agent, "a1");
    assert.equal(v.path, null);
    assert.equal(v.kind, "agent");
    assert.equal(v.glyph, "✦");
    assert.equal(v.paddingLeft, 22);
  }
});

test("an agent row's title and buttons: hidden, a cell, none, not loaded; ⌘ on a Mac, Ctrl elsewhere", () => {
  const one = rowView(agentRowInput(loaded({ cells: ["c1"] })), marks0);
  assert.equal(one.title, "a1 · ai_chat.tools · double-click: view its cell · drag onto the canvas · Ctrl-click: select more");
  assert.equal(one.go, "view the cell of a1");
  assert.equal(one.del, "delete a1 (the agent, not just its view)");
  const none = rowView(agentRowInput(loaded()), { ...marks0, mac: true });
  assert.equal(none.title, "a1 · ai_chat.tools · double-click: open it in a cell · drag onto the canvas · ⌘-click: select more");
  assert.equal(none.go, "open a1 in a cell");
  assert.match(rowView(agentRowInput(loaded({ cells: ["c1"], hidden: true })), marks0).title, / · hidden: double-click shows its cell and views it · /);
  const off = rowView(agentRowInput(decoOf(input())), marks0);
  assert.equal(off.title, "a1 · ? · not loaded");
  assert.ok(off.classes.includes("unloaded"));
  assert.equal(off.kind, null, "an agent not loaded here is not dragged");
  assert.equal(off.draggable, false);
  assert.equal(off.go, null);
  assert.equal(off.del, null);
  const noHandler = rowView(agentRowInput(decoOf(input({ rec: {} }))), marks0);
  assert.equal(noHandler.go, "open a1 in a cell");
  assert.equal(noHandler.del, null, "no handler: nothing to delete");
});

test("an agent with a display name shows it, and its id after it", () => {
  const v = rowView(agentRowInput(loaded({ rec: { display_name: "Helper" } })), marks0);
  assert.equal(v.name, "Helper");
  assert.equal(v.idSuffix, " · a1");
  assert.equal(rowView(agentRowInput(loaded()), marks0).idSuffix, null);
});

test("a marked agent row is marked by its agent key", () => {
  assert.ok(rowView(agentRowInput(loaded()), { ...marks0, marks: ["agent:a1"] }).classes.includes("marked"));
  assert.equal(rowKey(null, "x"), "agent:x");
  assert.equal(rowKey("p", "x"), "p");
});

test("the agents' group: only at the root, once the roster is in, with no filter, and with agents or an error", () => {
  const r = { done: true, error: null, ids: ["b", "a"] };
  assert.deepEqual(agentsGroupOf("", r, ["c", "a"], ""), { title: null, ids: ["a", "b", "c"] });
  assert.equal(agentsGroupOf("src", r, [], ""), null);
  assert.equal(agentsGroupOf("", { ...r, done: false }, [], ""), null);
  assert.equal(agentsGroupOf("", null, ["a"], ""), null);
  assert.equal(agentsGroupOf("", r, [], "x"), null);
  assert.deepEqual(agentsGroupOf("", r, [], "  "), { title: null, ids: ["a", "b"] }, "a blank filter is none");
  assert.equal(agentsGroupOf("", { ...r, ids: [] }, [], ""), null);
  assert.deepEqual(agentsGroupOf("", { done: true, error: "refused", ids: [] }, [], ""), { title: "refused", ids: [] });
});

test("the head: the host label and the new badge", () => {
  assert.equal(hostLabelOf(null), "◆ host");
  assert.equal(hostLabelOf("/home/p"), "◆ host · /home/p");
  assert.deepEqual(newBadgeOf([]), { hidden: true, text: "0 new" });
  assert.deepEqual(newBadgeOf(["a", "b"]), { hidden: false, text: "2 new" });
});

test("a row's drag item: an agent, a file, a folder; nothing for a row that is no drag source", () => {
  assert.deepEqual(dragItemOf("agent", undefined, "a1"), { kind: "agent", id: "a1" });
  assert.deepEqual(dragItemOf("file", "a.txt", undefined), { kind: "file", path: "a.txt" });
  assert.deepEqual(dragItemOf("dir", "src", undefined), { kind: "dir", path: "src" });
  assert.equal(dragItemOf("agent", undefined, undefined), null);
  assert.equal(dragItemOf("file", undefined, undefined), null);
  assert.equal(dragItemOf(undefined, "a.txt", undefined), null);
});
