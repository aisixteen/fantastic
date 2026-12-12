import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import vm from "node:vm";

// THE AGENT LIST'S STATE CHANGES (#923): what the list's handlers change in its state (a restore from
// its host, a fold, an open folder, the watches, a selected agent leaving the tree, an event of its
// agent), as the renderer's pure functions. The browser e2e checks one wiring per control.

const JS = fileURLToPath(new URL("../../../bundles/fantastic-agents/src/agents_renderer.js", import.meta.url));
const src = readFileSync(JS, "utf8").replace(/^export function mount/m, "function mount");
const ctx = vm.createContext({});
vm.runInContext(`${src}\nthis.api = { restoredInto, flipped, treeLost, watchPlan, heardInto, isDue };`, ctx);

type Due = { tree: boolean; inquiries: boolean; dirs: Record<string, boolean> };
type St = { selected: string; status: Record<string, string>; lines: Record<string, { text: string; ts: number }>; lists: Record<string, unknown> };
const api = (ctx as unknown as {
  api: {
    restoredInto(st: Partial<St>, m: unknown, me: string): Record<string, unknown> | null;
    flipped(map: Record<string, boolean>, key: string): Record<string, boolean>;
    treeLost(selected: string, tree: unknown): { selected: string; first: boolean } | null;
    watchPlan(want: string[], watching: Record<string, boolean>): { add: string[]; drop: string[] };
    heardInto(st: St, due: Due, ev: unknown): { status?: Record<string, string>; lines?: Record<string, unknown>; due?: Due } | null;
    isDue(due: Due): boolean;
  };
}).api;
// the vm's objects come from another realm: compared as plain JSON
const plain = (v: unknown): unknown => JSON.parse(JSON.stringify(v));

test("a restore for another view, or no restore, changes nothing", () => {
  assert.equal(api.restoredInto({}, null, "me"), null);
  assert.equal(api.restoredInto({}, { type: "state" }, "me"), null);
  assert.equal(api.restoredInto({}, { type: "restore", to: "other", state: { selected: "a" } }, "me"), null);
  assert.notEqual(api.restoredInto({}, { type: "restore", to: "me", state: {} }, "me"), null, "to this view");
  assert.notEqual(api.restoredInto({}, { type: "restore", state: {} }, "me"), null, "to no one: every view");
});

test("a restore naming the agent the host shows selects it and no file; nothing else is touched", () => {
  assert.deepEqual(plain(api.restoredInto({ selected: "x" }, { type: "restore", state: { selected: "a" } }, "me")), { selected: "a", selPath: "" });
});

test("a restore with selected \"\" asks for the first agent row, only when nothing is selected", () => {
  assert.deepEqual(plain(api.restoredInto({ selected: "" }, { type: "restore", state: { selected: "" } }, "me")), { first: true });
  assert.deepEqual(plain(api.restoredInto({ selected: "a" }, { type: "restore", state: { selected: "" } }, "me")), {});
  assert.deepEqual(plain(api.restoredInto({ selected: "" }, { type: "restore", state: {} }, "me")), {}, "no selected key: no first pick");
});

test("a restore with a kept state brings back the folds, the open folders, the files switch and full", () => {
  const r = api.restoredInto({}, { type: "restore", state: { folded: { a: true, b: false }, open: { src: true }, filesOn: true, full: true } }, "me");
  assert.deepEqual(plain(r), { folded: { a: true }, open: { src: true }, filesOn: true, full: true });
  const bare = api.restoredInto({}, { type: "restore", state: { folded: {} } }, "me");
  assert.deepEqual(plain(bare), { folded: {}, open: {}, filesOn: false, full: false }, "a kept state with nothing on: all off");
});

test("a flip turns a flag on and off again, and leaves the others and the old map alone", () => {
  const m = { a: true };
  const on = api.flipped(m, "b");
  assert.deepEqual(plain(on), { a: true, b: true });
  assert.deepEqual(plain(api.flipped(on, "b")), { a: true, b: false });
  assert.deepEqual(plain(api.flipped(m, "a")), { a: false });
  assert.deepEqual(m, { a: true });
  assert.deepEqual(plain(api.flipped(undefined as unknown as Record<string, boolean>, "x")), { x: true });
});

test("a selected agent that left the tree: nothing selected and the first row picked; one still there, or none, stands", () => {
  const tree = { id: "root", children: [{ id: "a", children: [] }] };
  assert.deepEqual(plain(api.treeLost("gone", tree)), { selected: "", first: true });
  assert.equal(api.treeLost("a", tree), null);
  assert.equal(api.treeLost("", tree), null);
  assert.equal(api.treeLost("gone", null), null, "no tree read: nothing to judge");
});

test("the watches: the folders wanted and not held start, those held and not wanted end", () => {
  assert.deepEqual(plain(api.watchPlan([".", "src"], { ".": true, old: true })), { add: ["src"], drop: ["old"] });
  assert.deepEqual(plain(api.watchPlan([], { ".": true })), { add: [], drop: ["."] }, "files off: every watch ends");
  assert.deepEqual(plain(api.watchPlan(["."], {})), { add: ["."], drop: [] });
  assert.deepEqual(plain(api.watchPlan(["."], { ".": true })), { add: [], drop: [] });
});

const ST: St = { selected: "", status: { a: "thinking" }, lines: {}, lists: { ".": [], src: [] } };
const NONE: Due = { tree: false, inquiries: false, dirs: {} };

test("an event: a new phase or line is drawn at once; a repeated phase or an unknown event is nothing", () => {
  assert.deepEqual(plain(api.heardInto(ST, NONE, { type: "status_changed", agent: "b", phase: "streaming" })), { status: { a: "thinking", b: "streaming" } });
  assert.deepEqual(plain(api.heardInto(ST, NONE, { type: "status_changed", agent: "a", phase: "idle" })), { status: {} }, "idle: at rest");
  assert.equal(api.heardInto(ST, NONE, { type: "status_changed", agent: "a", phase: "thinking" }), null, "the same phase");
  assert.equal(api.heardInto(ST, NONE, { type: "status_changed", agent: "z", phase: "idle" }), null, "idle for one at rest");
  assert.deepEqual(plain(api.heardInto(ST, NONE, { type: "line_summary_changed", agent: "a", text: "hi", ts: 5 })), { lines: { a: { text: "hi", ts: 5 } } });
  assert.equal(api.heardInto(ST, NONE, { type: "nope" }), null);
  assert.equal(api.heardInto(ST, NONE, { type: "tree_changed", error: "x" }), null, "a copy of a refused call");
});

test("an event that needs a read: the tree, the inquiries, or the folder that holds a changed entry, added to what is due", () => {
  assert.deepEqual(plain(api.heardInto(ST, NONE, { type: "tree_changed" })), { due: { tree: true, inquiries: false, dirs: {} } });
  assert.deepEqual(plain(api.heardInto(ST, NONE, { type: "inquiries_changed" })), { due: { tree: false, inquiries: true, dirs: {} } });
  const files = api.heardInto(ST, { tree: true, inquiries: false, dirs: { ".": true } }, { type: "files_changed", path: "src/a.ts", change: "added" });
  assert.deepEqual(plain(files), { due: { tree: true, inquiries: false, dirs: { ".": true, src: true } } });
  const unlisted = api.heardInto(ST, NONE, { type: "files_changed", path: "lib/a.ts", change: "removed" });
  assert.deepEqual(plain(unlisted), { due: { tree: false, inquiries: false, dirs: {} } }, "a folder the view does not list is not read");
  const held: Due = { tree: false, inquiries: false, dirs: {} };
  api.heardInto(ST, held, { type: "tree_changed" });
  assert.deepEqual(held, NONE, "what is due is not changed in place");
});

test("something is due when the tree, the inquiries or a folder wait to be read", () => {
  assert.equal(api.isDue(NONE), false);
  assert.equal(api.isDue({ tree: true, inquiries: false, dirs: {} }), true);
  assert.equal(api.isDue({ tree: false, inquiries: true, dirs: {} }), true);
  assert.equal(api.isDue({ tree: false, inquiries: false, dirs: { ".": true } }), true);
});
