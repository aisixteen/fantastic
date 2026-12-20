import { test } from "node:test";
import assert from "node:assert/strict";
import { ViewModel, computed, signal, view } from "@fantastic/client/vm.js";
import { fakeAgent, fakeClock, fakeKernel, flush, memoryStorage } from "./testkit.js";

// THE VIEW-MODEL BASE (#1100): a view-model owns its watches and effects and ends them once; a
// view is an effect over its signals. The test kit's fakes behave as the services they stand in
// for. No DOM.

/** A counter agent's view-model, the smallest shape: an input fed by a reply and by events, an
 *  output computed, a command that sends a verb. */
class CounterVM extends ViewModel {
  count = signal(null);
  label = computed(() => (this.count.value === null ? "…" : `${this.count.value} hits`));
  constructor({ agent }) {
    super();
    this.agent = agent;
    agent.reflect().then((r) => {
      if (!this.disposed) this.count.value = r.count;
    });
    this.own(agent.on((e) => {
      if (e.type === "hit") this.count.value = e.count;
    }));
  }
  hit() {
    void this.agent.call({ type: "hit" });
  }
}

test("a view-model is fed by its reply and its events, and its command sends the verb", async () => {
  const k = fakeKernel({ replies: { reflect: { count: 2 } } });
  const vm = new CounterVM({ agent: fakeAgent(k, "c1") });
  assert.equal(vm.label.value, "…", "nothing shown before the reply");
  await flush();
  assert.equal(vm.label.value, "2 hits");
  k.emit("c1", { type: "hit", count: 3 });
  assert.equal(vm.label.value, "3 hits");
  vm.hit();
  assert.deepEqual(k.sent("c1", "hit"), [{ type: "hit" }]);
  assert.equal(vm.label.value, "3 hits", "the command does not guess the answer: the event says it");
});

test("dispose ends the watches it owns, once; a reply landing after it changes nothing", async () => {
  const k = fakeKernel();
  const vm = new CounterVM({ agent: fakeAgent(k, "c1") });
  assert.equal(k.watching("c1"), 1);
  vm.dispose();
  vm.dispose();
  assert.equal(k.watching("c1"), 0);
  k.resolve("reflect", { count: 9 });
  await flush();
  assert.equal(vm.count.value, null);
  let ran = 0;
  vm.own(() => ran++);
  assert.equal(ran, 1, "what is owned after dispose ends at once");
});

test("a view re-renders when a signal it read changes, and not after its unmount", () => {
  const k = fakeKernel();
  const vm = new CounterVM({ agent: fakeAgent(k, "c1") });
  const root = { text: "" };
  let renders = 0;
  const off = view(root, vm, (r, m) => {
    renders++;
    r.text = m.label.value;
  });
  assert.deepEqual([root.text, renders], ["…", 1]);
  vm.count.value = 5;
  assert.deepEqual([root.text, renders], ["5 hits", 2]);
  off();
  vm.count.value = 6;
  assert.deepEqual([root.text, renders], ["5 hits", 2]);
});

test("the fake clock fires timers in time order as it ticks; intervals repeat", () => {
  const c = fakeClock(100);
  const fired = [];
  c.setTimeout(() => fired.push(`b@${c.now()}`), 20);
  c.setTimeout(() => fired.push(`a@${c.now()}`), 10);
  const iv = c.setInterval(() => fired.push(`i@${c.now()}`), 15);
  c.tick(31);
  assert.deepEqual(fired, ["a@110", "i@115", "b@120", "i@130"]);
  assert.equal(c.now(), 131);
  c.clearInterval(iv);
  c.tick(100);
  assert.equal(c.pending(), 0);
});

test("memory storage keeps strings by key, like localStorage", () => {
  const s = memoryStorage({ a: "1" });
  s.setItem("b", 2);
  assert.deepEqual([s.getItem("a"), s.getItem("b"), s.getItem("z"), s.length], ["1", "2", null, 2]);
  s.removeItem("a");
  assert.equal(s.getItem("a"), null);
});

test("a held call settles when the test says, with the value it gives", async () => {
  const k = fakeKernel();
  let got = null;
  k.call("x", { type: "state" }).then((r) => (got = r));
  assert.equal(k.held.length, 1);
  k.resolve("state", { v: 1 });
  await flush();
  assert.deepEqual(got, { v: 1 });
  assert.throws(() => k.resolve("state", {}), /no held call/);
});
