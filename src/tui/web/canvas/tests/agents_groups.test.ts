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

test("a top-level agent with AI agents below heads a group; its AI agents and the AI agents' direct tool children show", () => {
  const tree = n("root", [n("canvas", [n("chat_a"), n("notes")]), n("lead", [n("git"), n("github"), n("w_x", [n("reviewer"), n("worker_exec")])])]);
  const chats = { chat_a: true, lead: true, w_x: true, reviewer: true };
  assert.deepEqual(compact(tree, chats), [
    "canvas:0", "chat_a:1",
    "lead:0", "git:1", "github:1", "w_x:1", "reviewer:2", "worker_exec:2",
  ]);
});

test("tool-only top-level agents are hidden, with their whole subtree", () => {
  const tree = n("root", [n("provider", [n("provider_store")]), n("store"), n("lead"), n("web", [n("canvas_ws")])]);
  assert.deepEqual(compact(tree, { lead: true }), ["lead:0"]);
});

test("a tool agent between two AI agents is skipped; the AI agent below nests under the nearest shown ancestor", () => {
  const tree = n("root", [n("lead", [n("conn", [n("w_x", [n("term")])]), n("git")])]);
  assert.deepEqual(compact(tree, { lead: true, w_x: true }), ["lead:0", "conn:1", "w_x:2", "term:3", "git:1"]);
});

test("a tool agent below a tool agent is hidden unless it holds AI agents", () => {
  const tree = n("root", [n("canvas", [n("view", [n("deep")]), n("chat_a")])]);
  assert.deepEqual(compact(tree, { chat_a: true }), ["canvas:0", "chat_a:1"]);
});

test("Full shows the whole tree, root included", () => {
  const tree = n("root", [n("provider", [n("provider_store")]), n("lead", [n("git")])]);
  assert.deepEqual(shown(api.treeRows(tree, { lead: true }, {}, {}, {}, null, {})), ["root:0", "provider:1", "provider_store:2", "lead:1", "git:2"]);
});

test("folding a group head hides its subtree only", () => {
  const tree = n("root", [n("canvas", [n("chat_a")]), n("lead", [n("git")])]);
  assert.deepEqual(compact(tree, { chat_a: true, lead: true }, { canvas: true }), ["canvas:0", "lead:0", "git:1"]);
});
