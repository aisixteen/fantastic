import { test } from "node:test";
import assert from "node:assert/strict";
import { StarterVM, mount } from "../../../../lib/rust/crates/bundles/fantastic-py-agent/res/starters/python_agent/renderer.js";
import { fakeAgent, fakeKernel, flush } from "./testkit.js";

// THE PYTHON AGENT STARTER'S VIEW-MODEL (#1100): the agent's replies and events as one signal.
// No DOM for the view-model.

test("hello shows the reply; count shows the count the program emits", async () => {
  const kernel = fakeKernel({ replies: { hello: { hi: "there" }, count: { ok: true } } });
  const vm = new StarterVM({ agent: fakeAgent(kernel, "py") });
  await vm.hello();
  assert.equal(vm.out.value, '{"hi":"there"}');
  await vm.count();
  assert.deepEqual(kernel.sent("py").map((p) => p.type), ["hello", "count"]);
  kernel.emit("py", { type: "count", count: 3 });
  kernel.emit("py", { type: "other", count: 9 });
  assert.equal(vm.out.value, "count = 3");
});

test("a reply after dispose changes nothing; dispose ends the watch", async () => {
  const kernel = fakeKernel();
  const vm = new StarterVM({ agent: fakeAgent(kernel, "py") });
  const p = vm.hello();
  vm.dispose();
  assert.equal(kernel.watching("py"), 0);
  kernel.resolve("hello", { late: 1 });
  await p;
  assert.equal(vm.out.value, "");
});

test("mount wires the two buttons to the commands and draws into the pre", async () => {
  const kernel = fakeKernel({ replies: { hello: { n: 1 }, count: {} } });
  const els = { h: {}, c: {}, out: { textContent: "" } };
  const body = {};
  globalThis.document = {};
  const unmount = mount({ body, root: { getElementById: (id) => els[id] }, agent: fakeAgent(kernel, "py") });
  els.h.onclick();
  await flush();
  assert.equal(els.out.textContent, '{"n":1}');
  els.c.onclick();
  kernel.emit("py", { type: "count", count: 2 });
  assert.equal(els.out.textContent, "count = 2");
  unmount();
  assert.equal(kernel.watching("py"), 0);
  delete globalThis.document;
});
