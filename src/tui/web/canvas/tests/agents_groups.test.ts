import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import vm from "node:vm";

// THE AGENT LIST BY GROUP (#915): each top-level agent (a child of the kernel's root) is a group head at
// depth 0 and its whole subtree sits inside it at its depth: chats and every other agent alike.

const JS = fileURLToPath(new URL("../../../bundles/fantastic-agents/src/agents_renderer.js", import.meta.url));
const src = readFileSync(JS, "utf8").replace(/^export function mount/m, "function mount");
const ctx = vm.createContext({});
vm.runInContext(`${src}\nthis.api = { treeRows };`, ctx);
type Node = { id: string; children: Node[] };
type Row = { id: string; depth: number };
const api = (ctx as unknown as { api: { treeRows(...a: unknown[]): Row[] } }).api;

const n = (id: string, children: Node[] = []): Node => ({ id, children });
const shown = (rows: Row[]) => Array.from(rows, (r) => r.id + ":" + r.depth);
const compact = (tree: Node, chats: Record<string, boolean>, folded: Record<string, boolean> = {}) =>
  shown(api.treeRows(tree, chats, folded, {}, {}, null, { tools: true }));

test("each top-level agent heads a group, its subtree inside it at its depth", () => {
  const tree = n("root", [n("canvas", [n("chat_a"), n("notes")]), n("lead", [n("git"), n("github"), n("w_x", [n("reviewer")])])]);
  const chats = { chat_a: true, lead: true, w_x: true, reviewer: true };
  assert.deepEqual(compact(tree, chats), [
    "canvas:0", "chat_a:1", "notes:1",
    "lead:0", "git:1", "github:1", "w_x:1", "reviewer:2",
  ]);
});

test("a non-chat child (a terminal, a connector) shows under its parent, at any depth", () => {
  const tree = n("root", [n("lead", [n("cadencer"), n("git"), n("w_x", [n("term"), n("reviewer")])])]);
  const chats = { lead: true, w_x: true, reviewer: true };
  assert.deepEqual(compact(tree, chats), ["lead:0", "cadencer:1", "git:1", "w_x:1", "term:2", "reviewer:2"]);
});

test("a non-chat agent between two chats keeps its place and its children's depth", () => {
  const tree = n("root", [n("lead", [n("conn", [n("w_x")])])]);
  assert.deepEqual(compact(tree, { lead: true, w_x: true }), ["lead:0", "conn:1", "w_x:2"]);
});

test("a top-level agent that is not a chat is a group head too; the root's own row is left out", () => {
  const tree = n("root", [n("memory"), n("canvas", [n("notes")])]);
  assert.deepEqual(compact(tree, {}), ["memory:0", "canvas:0", "notes:1"]);
});

test("folding a group head hides its subtree only", () => {
  const tree = n("root", [n("canvas", [n("notes")]), n("lead", [n("git")])]);
  assert.deepEqual(compact(tree, {}, { canvas: true }), ["canvas:0", "lead:0", "git:1"]);
});
