import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import vm from "node:vm";

// THE AGENT LIST (#905): a host with nothing to show (a canvas with no cell) is answered by the list
// selecting its first agent row, the kernel's root left out.

const JS = fileURLToPath(new URL("../../../bundles/fantastic-agents/src/agents_renderer.js", import.meta.url));
const src = readFileSync(JS, "utf8").replace(/^export function mount/m, "function mount");
const ctx = vm.createContext({});
vm.runInContext(`${src}\nthis.api = { firstAgentRow, treeRows };`, ctx);
const api = (ctx as unknown as { api: { firstAgentRow(rows: unknown[], root: string): string; treeRows(...a: unknown[]): Array<{ id: string }> } }).api;

test("the first agent row is picked, never the root", () => {
  assert.equal(api.firstAgentRow([{ kind: "agent", id: "root" }, { kind: "agent", id: "lead", chat: true }, { kind: "agent", id: "w", chat: true }], "root"), "lead");
  assert.equal(api.firstAgentRow([{ kind: "file", path: "a" }, { kind: "agent", id: "lead", chat: true }], "root"), "lead");
});

test("non-chat agent rows are skipped: the first chat row is picked", () => {
  const rows = [{ kind: "agent", id: "root", chat: true }, { kind: "agent", id: "kernel_memory", chat: false }, { kind: "agent", id: "tool" }, { kind: "agent", id: "lead", chat: true }, { kind: "agent", id: "w", chat: true }];
  assert.equal(api.firstAgentRow(rows, "root"), "lead");
});

test("no chat row: nothing is picked", () => {
  assert.equal(api.firstAgentRow([{ kind: "agent", id: "kernel_memory", chat: false }, { kind: "agent", id: "t" }], "root"), "");
});

test("no agent row: nothing is picked", () => {
  assert.equal(api.firstAgentRow([], "root"), "");
  assert.equal(api.firstAgentRow([{ kind: "agent", id: "root" }], "root"), "");
});

test("on the real rows of a tree: the first chat row, the non-chat first group head (mem) skipped", () => {
  const tree = { id: "root", children: [{ id: "mem", children: [] }, { id: "lead", children: [{ id: "w", children: [] }] }] };
  const chats = { lead: true, w: true };
  const full = api.treeRows(tree, chats, {}, {}, {}, null, {});
  assert.equal(api.firstAgentRow(full, "root"), "lead");
  const compact = api.treeRows(tree, chats, {}, {}, {}, null, { tools: true });
  assert.equal(api.firstAgentRow(compact, "root"), "lead");
});
