import { test } from "node:test";
import assert from "node:assert/strict";
import { SchedulerVM, jobActs, mount, nextText, render, schedulerRows, schedulerState, verbsOf } from "../../../../lib/rust/crates/bundles/fantastic-scheduler/src/scheduler_renderer.js";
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

// A JOB'S CONTROLS (team #447). The page may call a verb here when the scheduler's reflect, read
// as the page, lists it.
const ALL = { verbs: { list: "", history: "", pause: "", resume: "", unschedule: "" } };
const acts = (vm, i = 1) => (vm.rows.value[i].acts ?? []).map((a) => a.label);

/** A view-model over one job `s1` whose `pause`, `resume` and `unschedule` change `state`. */
const controlled = (reflect, replies = {}) => {
  const state = { schedules: [job(0)], history: [] };
  const kernel = fakeKernel({
    replies: {
      list: () => ({ schedules: state.schedules.slice() }),
      history: () => ({ history: [] }),
      pause: () => ((state.schedules = [{ ...job(0), paused: true }]), { paused: true }),
      resume: () => ((state.schedules = [job(0)]), { resumed: true }),
      unschedule: () => ((state.schedules = []), { removed: true }),
      ...replies,
    },
  });
  const vm = new SchedulerVM({ agent: fakeAgent(kernel, "s"), clock: fakeClock(0), reflect });
  return { kernel, vm, state };
};

test("a running job has Pause, a paused one Resume, both Delete; each only when the page may call its verb", () => {
  const may = verbsOf(ALL);
  const running = { id: "s1", paused: false };
  const paused = { id: "s1", paused: true };
  assert.deepEqual(jobActs(running, may, null).map((a) => a.label), ["Pause", "Delete"]);
  assert.deepEqual(jobActs(paused, may, null).map((a) => a.label), ["Resume", "Delete"]);
  assert.deepEqual(jobActs(running, verbsOf({ verbs: { list: "", pause: "" } }), null).map((a) => a.label), ["Pause"]);
  assert.deepEqual(jobActs(paused, verbsOf({ verbs: { list: "", pause: "" } }), null), []);
  assert.deepEqual(jobActs(paused, verbsOf({ verbs: { unschedule: "" } }), null).map((a) => a.label), ["Delete"]);
  // a page with no line on the verbs (or a reflect that was refused) draws no control
  for (const none of [{ verbs: { list: "", history: "" } }, { error: "denied" }, null, undefined]) assert.deepEqual(jobActs(running, verbsOf(none), null), []);
  const s = schedulerState({ schedules: [job(0)] }, {});
  assert.equal(schedulerRows(s, 0)[1].acts, undefined, "no rights given: a plain text row");
  assert.equal(schedulerRows(s, 0, { may }).filter((r) => r.acts !== undefined).length, 1, "only the job's own line carries controls");
});

test("Pause and Resume call the verb on that schedule and the row follows", async () => {
  const { kernel, vm } = controlled(ALL);
  await flush();
  assert.deepEqual(acts(vm), ["Pause", "Delete"]);
  await vm.act("s1", "pause");
  assert.deepEqual(kernel.sent("s", "pause"), [{ type: "pause", schedule_id: "s1" }]);
  assert.match(texts(vm)[1], /PAUSED$/);
  assert.deepEqual(acts(vm), ["Resume", "Delete"]);
  await vm.act("s1", "resume");
  assert.deepEqual(kernel.sent("s", "resume"), [{ type: "resume", schedule_id: "s1" }]);
  assert.deepEqual(acts(vm), ["Pause", "Delete"]);
});

test("Delete asks in the row first: No sends nothing, Yes unschedules", async () => {
  const { kernel, vm } = controlled(ALL);
  await flush();
  vm.act("s1", "delete");
  assert.deepEqual(acts(vm), ["Delete this schedule?", "Yes", "No"]);
  assert.deepEqual(kernel.sent("s", "unschedule"), [], "asking sends nothing");
  vm.act("s1", "no");
  assert.deepEqual(acts(vm), ["Pause", "Delete"]);
  assert.deepEqual(kernel.sent("s", "unschedule"), []);
  vm.act("s1", "delete");
  await vm.act("s1", "yes");
  assert.deepEqual(kernel.sent("s", "unschedule"), [{ type: "unschedule", schedule_id: "s1" }]);
  assert.deepEqual(texts(vm), ["JOBS · 0", "  nothing scheduled"]);
});

test("a refused control is shown and the next one that works clears it", async () => {
  let refuse = true;
  const { vm } = controlled(ALL, { pause: () => (refuse ? { error: "denied" } : { paused: true }) });
  await flush();
  await vm.act("s1", "pause");
  assert.equal(texts(vm)[0], "refused: denied");
  assert.deepEqual(acts(vm, 2), ["Pause", "Delete"]);
  refuse = false;
  await vm.act("s1", "pause");
  assert.equal(texts(vm)[0], "JOBS · 1");
});

test("a verb the page may not call is never sent", async () => {
  const { kernel, vm } = controlled({ verbs: { list: "", history: "" } });
  await flush();
  assert.deepEqual(acts(vm), []);
  for (const a of ["pause", "resume", "yes", "tick_now"]) await vm.act("s1", a);
  assert.deepEqual(kernel.calls.map((c) => c.payload.type).filter((t) => t !== "list" && t !== "history"), []);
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
  addEventListener(type, fn) {
    if (type === "click") this.click = fn;
  }
}

test("the row draws its controls as buttons after its text, and a press reaches the model", async () => {
  const { kernel, vm } = controlled(ALL);
  await flush();
  const body = new El();
  globalThis.document = { createElement: (tag) => Object.assign(new El(), { tag }) };
  try {
    render(body, vm);
    const row = body.children[1];
    assert.equal(row.textContent, "  s1  t · reflect  every 3600s  next in 3700s  runs 0");
    const drawn = row.children[0].children;
    assert.deepEqual(drawn.map((b) => [b.tag, b.className, b.textContent]), [["button", "act-pause", "Pause"], ["button", "act-delete", "Delete"]]);
    assert.equal(body.children[2].children.length, 0, "the last-result row has none");
    drawn[1].click();
    render(body, vm);
    const asked = body.children[1].children[0].children;
    assert.deepEqual(asked.map((b) => [b.tag, b.textContent]), [["span", "Delete this schedule?"], ["button", "Yes"], ["button", "No"]]);
    asked[1].click();
    await flush();
    assert.deepEqual(kernel.sent("s", "unschedule"), [{ type: "unschedule", schedule_id: "s1" }]);
  } finally {
    delete globalThis.document;
  }
});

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
