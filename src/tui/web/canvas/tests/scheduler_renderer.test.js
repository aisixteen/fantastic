import { test } from "node:test";
import assert from "node:assert/strict";
import { SchedulerVM, mount, nextText, schedulerRows, schedulerState } from "../../../../lib/rust/crates/bundles/fantastic-scheduler/src/scheduler_renderer.js";
import { fakeAgent, fakeClock, fakeKernel, fakePage, flush } from "./testkit.js";

// THE SCHEDULER'S VIEW-MODEL (#1100): it reads `list` and `history` through its own verbs, and a
// change the scheduler publishes (`scheduled`, `schedule_fired`, `unscheduled`) reads them again
// by itself. Scheduling, a fire and an unschedule have no page route, so the live redraw is held
// here, not in the canvas e2e. The clock is injected; no DOM.

const job = (runs) => ({ id: "s1", target: "t", payload: { type: "reflect" }, interval_seconds: 3600, next_run: 3700, run_count: runs });

const make = (state) => {
  const kernel = fakeKernel({
    replies: {
      list: () => ({ schedules: state.schedules.slice() }),
      history: () => ({ history: state.history.slice() }),
    },
  });
  const clock = fakeClock(100_000);
  const vm = new SchedulerVM({ agent: fakeAgent(kernel, "s"), clock });
  return { kernel, clock, vm };
};
const texts = (vm) => vm.rows.value.map((r) => `${"  ".repeat(r.depth ?? 0)}${r.text}`);

test("a job, its run and its removal the scheduler publishes are drawn by themselves", async () => {
  const state = { schedules: [], history: [] };
  const { kernel, vm } = make(state);
  await flush();
  assert.deepEqual(texts(vm), ["JOBS · 0", "  nothing scheduled"]);
  state.schedules = [job(0)];
  kernel.emit("s", { type: "scheduled" });
  await flush();
  assert.deepEqual(texts(vm), ["JOBS · 1", "  s1  t · reflect  every 3600s  next in 3600s  runs 0", "    last: no runs yet"]);
  state.schedules = [job(1)];
  state.history = [{ schedule_id: "s1", ts: 1, result: { id: "t" } }];
  kernel.emit("s", { type: "schedule_fired" });
  await flush();
  assert.equal(texts(vm)[1], "  s1  t · reflect  every 3600s  next in 3600s  runs 1");
  assert.equal(texts(vm)[2], '    last: ok {"id":"t"}');
  state.schedules = [];
  kernel.emit("s", { type: "unscheduled" });
  await flush();
  assert.deepEqual(texts(vm), ["JOBS · 0", "  nothing scheduled"]);
});

test("the next run is counted from the injected clock when the reads landed", async () => {
  const state = { schedules: [job(0)], history: [] };
  const { clock, vm } = make(state);
  await flush();
  assert.match(texts(vm)[1], /next in 3600s/);
  clock.tick(3_700_000);
  assert.match(texts(vm)[1], /next in 3600s/, "a clock moving alone draws nothing");
  await vm.read();
  assert.match(texts(vm)[1], /next due  runs 0$/);
  assert.equal(nextText(null, 5), "-");
  assert.equal(nextText(10, 5), "in 5s");
  assert.equal(nextText(5, 5), "due");
});

test("a paused job, an error fire and a refusal are shown", () => {
  const s = schedulerState(
    { schedules: [{ ...job(2), paused: true }] },
    { history: [{ schedule_id: "s1", ts: 2, error: "boom" }] },
  );
  assert.deepEqual(schedulerRows(s, 0).map((r) => r.text), ["JOBS · 1", "s1  t · reflect  every 3600s  next in 3700s  runs 2  PAUSED", "last: ERROR boom"]);
  assert.equal(schedulerRows(schedulerState({ error: "denied" }, {}), 0)[0].text, "refused: denied");
});

test("an event the view does not name reads nothing; dispose ends the watch", async () => {
  const { kernel, vm } = make({ schedules: [], history: [] });
  await flush();
  const before = kernel.calls.length;
  kernel.emit("s", { type: "boot" });
  await flush();
  assert.equal(kernel.calls.length, before);
  vm.dispose();
  assert.equal(kernel.watching("s"), 0);
});

class El {
  children = [];
  className = "";
  textContent = "";
  appendChild(c) {
    this.children.push(c);
    return c;
  }
  append(...cs) {
    this.children.push(...cs);
  }
  replaceChildren() {
    this.children = [];
  }
  remove() {}
  addEventListener() {}
}

test("mount draws the rows into its body and unmounting stops the live reads", async () => {
  const kernel = fakeKernel({ replies: { list: { schedules: [] }, history: { history: [] } } });
  const body = new El();
  globalThis.document = { createElement: () => new El() };
  try {
    const unmount = mount({ root: new El(), body, agent: fakeAgent(kernel, "s") });
    await flush();
    assert.deepEqual(body.children[0].children[2].children.map((c) => c.textContent), ["JOBS · 0", "  nothing scheduled"]);
    unmount();
    assert.equal(kernel.watching("s"), 0);
  } finally {
    delete globalThis.document;
  }
});

test("the page's socket came back: list and history are read again", async () => {
  const kernel = fakeKernel({ replies: { list: { schedules: [] }, history: { fires: [] } } });
  const page = fakePage();
  const vm = new SchedulerVM({ agent: fakeAgent(kernel, "s"), clock: fakeClock(0), page });
  await flush();
  page.reconnect();
  await flush();
  assert.deepEqual([kernel.sent("s", "list").length, kernel.sent("s", "history").length], [2, 2]);
  vm.dispose();
  assert.equal(page.listening(), 0);
});
