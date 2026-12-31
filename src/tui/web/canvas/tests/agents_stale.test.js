import { test } from "node:test";
import assert from "node:assert/strict";
import * as api from "../../../bundles/fantastic-agents/src/agents_renderer.js";

// THE AGENT LIST (#915): the agent it has selected (the one the canvas shows in fit) is deleted, from the
// CLI or another tab. The list reads its tree again on `tree_changed`; with the selected agent gone from the
// new tree it selects its first chat agent row, the same `select` a click sends, so the canvas follows.


const node = (id, children = []) => ({ id, children });
const flush = async () => {
  for (let i = 0; i < 6; i++) await new Promise((r) => setImmediate(r));
};

// an element that takes any property and any call, and draws nothing (it has no canvas for a robot)
function fakeEl() {
  const own = { getContext: undefined };
  return new Proxy(own, {
    get: (t, k) => (typeof k === "string" && k in t ? t[k] : () => fakeEl()),
    set: (t, k, v) => {
      if (typeof k === "string") t[k] = v;
      return true;
    },
  });
}

// the mounted module draws with this page's document
globalThis.document = { createElement: () => fakeEl() };
globalThis.window = { addEventListener() {}, removeEventListener() {} };

function start(first, chats) {
  let tree = first;
  const posts = [];
  const topics = {};
  let heard = () => {};
  const mount = api.mount;
  const unmount = mount({
    id: "agents",
    root: fakeEl(),
    body: fakeEl(),
    page: { skin: "" },
    agent: {
      call: (p) =>
        Promise.resolve(p.type === "tree" ? { id: tree.id, tree } : p.type === "chats" ? { tree: chats } : p.type === "inquiries" ? { inquiries: [] } : {}),
      reflect: () => Promise.resolve({}),
      on: (fn) => ((heard = fn), () => {}),
    },
    bus: {
      on: (topic, fn) => ((topics[topic] ||= []).push(fn), () => {}),
      post: (_topic, msg) => void posts.push(msg),
    },
  });
  return {
    selects: () => posts.filter((p) => p["type"] === "select").map((p) => p["id"]),
    restore: (selected) => (topics["sidebar"] || []).forEach((fn) => fn({ type: "restore", state: { selected } })),
    change: async (next) => {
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
