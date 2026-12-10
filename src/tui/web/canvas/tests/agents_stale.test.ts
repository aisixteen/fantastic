import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import vm from "node:vm";

// THE AGENT LIST (#915): the agent it has selected (the one the canvas shows in fit) is deleted, from the
// CLI or another tab. The list reads its tree again on `tree_changed`; with the selected agent gone from the
// new tree it selects its first chat agent row, the same `select` a click sends, so the canvas follows.

const JS = fileURLToPath(new URL("../../../bundles/fantastic-agents/src/agents_renderer.js", import.meta.url));
const src = readFileSync(JS, "utf8").replace(/^export function mount/m, "function mount");

type Node = { id: string; children: Node[] };
const node = (id: string, children: Node[] = []): Node => ({ id, children });
const flush = async (): Promise<void> => {
  for (let i = 0; i < 6; i++) await new Promise((r) => setImmediate(r));
};

// an element that takes any property and any call, and draws nothing
function fakeEl(): Record<string, unknown> {
  const own: Record<string, unknown> = {};
  return new Proxy(own, {
    get: (t, k) => (typeof k === "string" && k in t ? t[k] : () => fakeEl()),
    set: (t, k, v) => {
      if (typeof k === "string") t[k] = v;
      return true;
    },
  });
}

function start(first: Node, chats: string[]) {
  let tree = first;
  const posts: Array<Record<string, unknown>> = [];
  const topics: Record<string, Array<(m: unknown) => void>> = {};
  let heard: (ev: unknown) => void = () => {};
  const vctx = vm.createContext({ document: { createElement: () => fakeEl() }, CSS: {}, setInterval, clearInterval });
  vm.runInContext(`${src}\nthis.mount = mount;`, vctx);
  const mount = (vctx as unknown as { mount(c: unknown): () => void }).mount;
  const unmount = mount({
    id: "agents",
    root: fakeEl(),
    body: fakeEl(),
    page: { skin: "" },
    agent: {
      call: (p: { type: string }) =>
        Promise.resolve(p.type === "tree" ? { id: tree.id, tree } : p.type === "chats" ? { tree: chats } : p.type === "inquiries" ? { inquiries: [] } : {}),
      reflect: () => Promise.resolve({}),
      on: (fn: (ev: unknown) => void) => ((heard = fn), () => {}),
    },
    bus: {
      on: (topic: string, fn: (m: unknown) => void) => ((topics[topic] ||= []).push(fn), () => {}),
      post: (_topic: string, msg: Record<string, unknown>) => void posts.push(msg),
    },
  });
  return {
    selects: () => posts.filter((p) => p["type"] === "select").map((p) => p["id"]),
    restore: (selected: string) => (topics["sidebar"] || []).forEach((fn) => fn({ type: "restore", state: { selected } })),
    change: async (next: Node) => {
      tree = next;
      heard({ type: "tree_changed" });
      await flush();
    },
    unmount,
  };
}

test("the selected agent leaves the tree: the list selects its first agent row", async () => {
  const list = start(node("root", [node("mem"), node("lead"), node("x")]), ["lead", "x"]);
  await flush();
  try {
    list.restore("x");
    await flush();
    assert.deepEqual(list.selects(), [], "the host named x: nothing is sent");
    await list.change(node("root", [node("mem"), node("lead")]));
    assert.deepEqual(list.selects(), ["lead"], "the first chat row: the non-chat group head mem is skipped");
  } finally {
    list.unmount();
  }
});

test("the selected agent stays in the tree: nothing is selected", async () => {
  const list = start(node("root", [node("mem"), node("lead"), node("x")]), ["lead", "x"]);
  await flush();
  try {
    list.restore("x");
    await list.change(node("root", [node("mem"), node("lead"), node("x"), node("y")]));
    assert.deepEqual(list.selects(), []);
  } finally {
    list.unmount();
  }
});

test("a host showing nothing: the list selects the first chat row, not the non-chat group head", async () => {
  const list = start(node("root", [node("mem"), node("lead"), node("x")]), ["lead", "x"]);
  await flush();
  try {
    list.restore("");
    await flush();
    assert.deepEqual(list.selects(), ["lead"]);
  } finally {
    list.unmount();
  }
});

test("the selected chat leaves and no chat agent remains: nothing is selected", async () => {
  const list = start(node("root", [node("mem"), node("x")]), ["x"]);
  await flush();
  try {
    list.restore("x");
    await list.change(node("root", [node("mem")]));
    assert.deepEqual(list.selects(), []);
  } finally {
    list.unmount();
  }
});
